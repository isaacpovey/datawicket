use datawicket_core::{
    catalog::ObjectRef,
    operation::{Risk, Trait},
};
use mongodb::bson::{Bson, Document};

use super::{
    Label, Place, affecting, database, filter::names_a_field, is_database_name,
    operators::Operators, writing_to,
};

/// Fields that any command can have, and that change nothing about what it does.
const ON_ANY_COMMAND: &str = "comment maxTimeMS readConcern writeConcern";

/// What the name of a command is next to.
#[derive(Clone, Copy)]
enum Subject {
    Collection,
    /// A collection of which no document is read.
    CollectionItself,
    /// The name of a collection, or a number for the whole database.
    CollectionOrNumber,
    Anything,
}

struct Read {
    name: &'static str,
    subject: Subject,
    fields: &'static str,
}

/// Reads without any fields of its own.
const fn read(name: &'static str, subject: Subject) -> Read {
    Read {
        name,
        subject,
        fields: "",
    }
}

impl Read {
    const fn with(self, fields: &'static str) -> Self {
        Self { fields, ..self }
    }
}

/// The commands that only read, with every field they are known to have.
const READS: [Read; 17] = [
    read("find", Subject::Collection).with(
        "allowDiskUse allowPartialResults awaitData batchSize collation filter hint let limit max
         min noCursorTimeout projection returnKey showRecordId singleBatch skip sort tailable",
    ),
    read("aggregate", Subject::CollectionOrNumber)
        .with("allowDiskUse bypassDocumentValidation collation cursor explain hint let pipeline"),
    read("count", Subject::Collection).with("collation hint limit query skip"),
    read("distinct", Subject::Collection).with("collation hint key query"),
    read("listIndexes", Subject::CollectionItself).with("cursor"),
    read("collStats", Subject::CollectionItself).with("scale"),
    read("listCollections", Subject::Anything).with("authorizedCollections cursor filter nameOnly"),
    read("dbStats", Subject::Anything).with("freeStorage scale"),
    read("listDatabases", Subject::Anything).with("authorizedDatabases filter nameOnly"),
    read("ping", Subject::Anything),
    read("hello", Subject::Anything),
    read("isMaster", Subject::Anything),
    read("ismaster", Subject::Anything),
    read("buildInfo", Subject::Anything),
    read("buildinfo", Subject::Anything),
    read("connectionStatus", Subject::Anything).with("showPrivileges"),
    read("serverStatus", Subject::Anything),
];

const INSERT: &str = "bypassDocumentValidation documents ordered";
const UPDATE: &str = "bypassDocumentValidation let ordered updates";
const DELETE: &str = "deletes let ordered";
const FIND_AND_MODIFY: &str = "arrayFilters bypassDocumentValidation collation fields hint let new
     query remove sort update upsert";

const COLL_MOD: &str = "cappedMax cappedSize changeStreamPreAndPostImages dryRun expireAfterSeconds
     index pipeline timeseries validationAction validationLevel validator viewOn";
const CREATE: &str = "capped changeStreamPreAndPostImages clusteredIndex collation encryptedFields
     expireAfterSeconds indexOptionDefaults max pipeline size storageEngine timeseries
     validationAction validationLevel validator viewOn";
const CREATE_INDEXES: &str = "commitQuorum indexes";
const DROP_INDEXES: &str = "index";
const RENAME: &str = "dropTarget to";
const MAP_REDUCE: &str = "bypassDocumentValidation collation finalize jsMode limit map out query
     reduce scope sort verbose";

const ONE_UPDATE: &str = "arrayFilters c collation hint multi q sort u upsert";
const ONE_DELETE: &str = "collation hint limit q";

struct Command<'a> {
    database: &'a str,
    name: &'a str,
    subject: &'a Bson,
    body: &'a Document,
}

/// The label of `body` when it is sent to the database `on`. The server takes the first field as
/// the name of the command.
pub(crate) fn label(on: &str, body: &Document) -> Label {
    let Some((name, subject)) = body.iter().next() else {
        return Label::not_understood();
    };
    let command = Command {
        database: on,
        name,
        subject,
        body,
    };
    Label::of_all([
        command.by_name(),
        command.by_field_names(),
        command.by_operators(),
    ])
}

impl Command<'_> {
    fn by_name(&self) -> Label {
        match self.name {
            "insert" => self.writes(INSERT),
            "update" => self
                .writes(UPDATE)
                .and(self.statements("updates", update_label)),
            "delete" => self
                .writes(DELETE)
                .and(self.statements("deletes", delete_label)),
            "findAndModify" | "findandmodify" => self.writes(FIND_AND_MODIFY),
            "explain" => match self.subject.as_document() {
                Some(explained) => label(self.database, explained).and(self.has_only("verbosity")),
                None => Label::not_understood(),
            },
            "collMod" => self.changes_schema(COLL_MOD),
            "create" => self.changes_schema(CREATE),
            "createIndexes" => self.changes_schema(CREATE_INDEXES),
            "deleteIndexes" | "dropIndexes" => self.changes_schema(DROP_INDEXES),
            "drop" => self.changes_schema(""),
            "renameCollection" => Label::of_all([
                Label::high(Trait::ChangesSchema),
                on_namespace(Some(self.subject)),
                on_namespace(self.body.get("to")),
                self.has_only(RENAME),
            ]),
            "mapReduce" | "mapreduce" => {
                Label::high(Trait::HiddenEffects).and(self.writes(MAP_REDUCE))
            }
            // Its label comes with the names of its fields
            "dropDatabase" => self.has_only(""),
            _ => self.reads(),
        }
    }

    /// For fields that no command may have, whatever its name is.
    fn by_field_names(&self) -> Label {
        // `dropDatabase` has no filter to miss and no collection to name. It is always refused, so
        // it counts in any case and next to any other name.
        let drops_database = |name: &String| name.eq_ignore_ascii_case("dropDatabase");
        Label::of_all(self.body.keys().map(|name| match name {
            name if drops_database(name) => {
                Label::high(Trait::DropsDatabase).and(Label::on(database(self.database)))
            }
            // The driver writes these, so one that is here already would be there twice
            name if name.starts_with('$') => Label::not_understood(),
            _ => Label::plain(Risk::Read),
        }))
    }

    /// Documents to insert are data. What looks like an operator in there is not one.
    fn by_operators(&self) -> Label {
        let operators = Operators {
            database: self.database,
        };
        let is_data = |name: &str| self.name == "insert" && name == "documents";
        Label::of_all(
            self.body
                .iter()
                .filter(|(name, _)| !is_data(name))
                .map(|(_, value)| operators.in_value(value)),
        )
    }

    fn reads(&self) -> Label {
        let Some(known) = READS.iter().find(|known| known.name == self.name) else {
            return Label::not_understood().and(Label::on(database(self.database)));
        };
        let subject = match (known.subject, self.subject) {
            (Subject::Collection | Subject::CollectionOrNumber, Bson::String(_)) => self
                .collection()
                .map_or_else(Label::not_understood, Label::reading),
            (Subject::CollectionItself, Bson::String(_)) => self
                .collection()
                .map_or_else(Label::not_understood, Label::on),
            (Subject::CollectionOrNumber, Bson::Int32(1)) | (Subject::Anything, _) => {
                Label::on(database(self.database))
            }
            (Subject::Collection | Subject::CollectionItself | Subject::CollectionOrNumber, _) => {
                Label::not_understood()
            }
        };
        subject.and(self.has_only(known.fields))
    }

    fn writes(&self, fields: &str) -> Label {
        self.collection()
            .map_or_else(Label::not_understood, writing_to)
            .and(self.has_only(fields))
    }

    fn changes_schema(&self, fields: &str) -> Label {
        Label::high(Trait::ChangesSchema).and(self.writes(fields))
    }

    fn collection(&self) -> Option<ObjectRef> {
        Place {
            database: self.database,
            collection: self.subject.as_str()?,
        }
        .object()
    }

    fn has_only(&self, fields: &str) -> Label {
        let others = self.body.keys().skip(1);
        has_only(others, &[fields, ON_ANY_COMMAND])
    }

    fn statements(&self, field: &str, label: fn(&Document) -> Label) -> Label {
        let Ok(statements) = self.body.get_array(field) else {
            return Label::not_understood();
        };
        Label::of_all(statements.iter().map(|statement| {
            statement
                .as_document()
                .map_or_else(Label::not_understood, label)
        }))
    }
}

/// A field that is not known may do anything, such as pointing the command somewhere else.
fn has_only<'a>(names: impl Iterator<Item = &'a String>, known: &[&str]) -> Label {
    let is_known = |name: &String| {
        let mut known = known.iter().flat_map(|names| names.split_whitespace());
        known.any(|known| known == name)
    };
    match names.into_iter().all(is_known) {
        true => Label::plain(Risk::Read),
        false => Label::not_understood(),
    }
}

fn update_label(update: &Document) -> Label {
    let is_for_one = matches!(update.get("multi"), None | Some(Bson::Boolean(false)));
    let filter = match is_for_one {
        true => Label::plain(Risk::Read),
        false => needs_filter(update),
    };
    filter.and(has_only(update.keys(), &[ONE_UPDATE]))
}

fn delete_label(delete: &Document) -> Label {
    let is_for_one = matches!(delete.get("limit"), Some(Bson::Int32(1)));
    let filter = match is_for_one {
        true => Label::plain(Risk::Read),
        false => needs_filter(delete),
    };
    filter.and(has_only(delete.keys(), &[ONE_DELETE]))
}

fn needs_filter(statement: &Document) -> Label {
    match statement.get_document("q") {
        Ok(filter) if names_a_field(filter) => Label::plain(Risk::Read),
        Ok(_) => Label::high(Trait::NoFilter),
        Err(_) => Label::not_understood(),
    }
}

/// `"shop.orders"`, which is how a rename names both collections.
fn on_namespace(name: Option<&Bson>) -> Label {
    name.and_then(Bson::as_str)
        .and_then(|name| name.split_once('.'))
        .filter(|(database, _)| is_database_name(database))
        .and_then(|(database, collection)| {
            Place {
                database,
                collection,
            }
            .object()
        })
        .map_or_else(Label::not_understood, affecting)
}
