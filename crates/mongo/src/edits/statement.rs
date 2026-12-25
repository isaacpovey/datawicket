use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    engine::EngineError,
    operation::Operation,
    value::Value,
};
use mongodb::bson::{Bson, Document, RawDocumentBuf, doc};

use crate::{
    catalog::{Namespace, type_name},
    script::{Label, label},
    value::{ValueError, plain_name, sent_value, to_bson, to_shell_text},
};

const ID: &str = "_id";
/// A collection can have rules by which `"Ada"` equals `"ada"`. Those would find a document that
/// somebody else has changed.
const EXACT: &str = "simple";
const DOCUMENT: &str = "$$ROOT";
const OUTER: &str = "$$outer";
/// Stands for a field that cannot be there. An edit that starts from this very value fails on
/// the server instead.
const NOWHERE: Bson = Bson::MinKey;

/// The command that saves one edit, and how somebody would type it.
#[derive(Debug, PartialEq)]
pub(super) struct Statement {
    pub operation: Operation,
    pub database: String,
    pub command: Document,
}

/// A method and its arguments, which hold the same as the command.
struct Call {
    method: &'static str,
    arguments: Vec<Bson>,
    command: Document,
}

impl Statement {
    pub(super) fn of(edit: &RowEdit, default_database: &str) -> Result<Self, EngineError> {
        let ObjectRef {
            kind: ObjectKind::Collection,
            path,
        } = &edit.object
        else {
            return unsupported("editing anything but a collection");
        };
        let [database, collection] = path.as_slice() else {
            return unsupported("editing anything but a collection");
        };
        let namespace = Namespace {
            database: database.clone(),
            collection: collection.clone(),
        };
        let call = Call::of(&edit.change, collection)?;
        let arguments = call.arguments.iter().map(shell_text);
        let arguments = arguments.collect::<Result<Vec<_>, _>>()?.join(", ");
        let Label {
            risk,
            traits,
            objects,
            reads: _,
        } = label(database, &call.command);
        Ok(Self {
            operation: Operation {
                summary: format!("{} {}", call.method, plain_name(collection)),
                source: format!(
                    "{}.{}({arguments})",
                    namespace.in_shell(default_database),
                    call.method
                ),
                risk,
                objects,
                traits,
            },
            database: namespace.database,
            command: call.command,
        })
    }
}

impl Call {
    fn of(change: &RowChange, collection: &str) -> Result<Self, EngineError> {
        Ok(match change {
            RowChange::Insert { fields } => {
                let new = document(fields)?;
                Self {
                    method: "insertOne",
                    arguments: vec![new.clone().into()],
                    command: doc! { "insert": collection, "documents": [new] },
                }
            }
            RowChange::Update { key, fields } => {
                let filter = unchanged(id(key)?, fields)?;
                let update = doc! { "$set": new_values(fields)? };
                let statement = doc! {
                    "q": filter.clone(), "u": update.clone(), "multi": false, "collation": exact(),
                };
                Self {
                    method: "updateOne",
                    arguments: vec![filter.into(), update.into(), options()],
                    command: doc! { "update": collection, "updates": [statement] },
                }
            }
            RowChange::Replace { key, before, after } => {
                let filter = whole(key, before)?;
                let new = replacement(key, after)?;
                let statement = doc! {
                    "q": filter.clone(), "u": new.clone(), "multi": false, "collation": exact(),
                };
                Self {
                    method: "replaceOne",
                    arguments: vec![filter.into(), new.into(), options()],
                    command: doc! { "update": collection, "updates": [statement] },
                }
            }
            RowChange::Delete { key, before } => {
                let filter = whole(key, before)?;
                let statement = doc! { "q": filter.clone(), "limit": 1, "collation": exact() };
                Self {
                    method: "deleteOne",
                    arguments: vec![filter.into(), options()],
                    command: doc! { "delete": collection, "deletes": [statement] },
                }
            }
        })
    }
}

fn exact() -> Document {
    doc! { "locale": EXACT }
}

fn options() -> Bson {
    doc! { "collation": exact() }.into()
}

fn id(key: &[(String, Value)]) -> Result<Bson, EngineError> {
    match key {
        [(name, id)] if name == ID => to_bson(id).map_err(|error| unfit(&error)),
        _ => unsupported("editing a document without its _id"),
    }
}

fn document(fields: &[(String, Value)]) -> Result<Document, EngineError> {
    let new = to_bson(&Value::Document(fields.to_vec())).map_err(|error| unfit(&error))?;
    let Bson::Document(new) = new else {
        return unsupported("a new row that is not a document");
    };
    Ok(new)
}

/// The new document, with its id in front. The server takes one that starts with a `$` for a list
/// of changes.
fn replacement(
    key: &[(String, Value)],
    after: &[(String, Value)],
) -> Result<Document, EngineError> {
    check_id(key, after)?;
    let (ids, others): (Vec<_>, _) = after.iter().cloned().partition(|(name, _)| name == ID);
    document(&[ids, others].concat())
}

/// Compares the bytes: `0.0` equals `-0.0` but is another id, and NaN does not equal itself.
fn check_id(key: &[(String, Value)], of: &[(String, Value)]) -> Result<(), EngineError> {
    let ids: Vec<_> = of.iter().filter(|(name, _)| name == ID).cloned().collect();
    match encoded(&doc! { ID: id(&ids)? })? == encoded(&doc! { ID: id(key)? })? {
        true => Ok(()),
        false => unsupported("changing _id"),
    }
}

fn encoded(document: &Document) -> Result<RawDocumentBuf, EngineError> {
    RawDocumentBuf::try_from(document).or_else(|_| unsupported("this document"))
}

fn new_values(fields: &[FieldChange]) -> Result<Document, EngineError> {
    let mut new = Document::new();
    for field in fields {
        let path = path(&field.path)?.join(".");
        if new
            .insert(path, to_bson(&field.after).map_err(|error| unfit(&error))?)
            .is_some()
        {
            return unsupported("changing a field twice in one edit");
        }
    }
    match new.is_empty() {
        true => unsupported("an edit without changes"),
        false => Ok(new),
    }
}

/// Names that `$set` would read in another way have no other way to be set.
fn path(path: &[String]) -> Result<&[String], EngineError> {
    let is_plain =
        |name: &String| !name.is_empty() && !name.starts_with('$') && !name.contains(['.', '\0']);
    match path {
        [first, ..] if first == ID => unsupported("changing _id"),
        [_, ..] if path.iter().all(is_plain) => Ok(path),
        _ => unsupported("editing a field with this name"),
    }
}

/// Finds the document only while each field still has the value that was edited.
fn unchanged(id: Bson, fields: &[FieldChange]) -> Result<Document, EngineError> {
    let checks = fields
        .iter()
        .map(|field| has_value(&field_at(path(&field.path)?), &field.before))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(doc! { ID: { "$eq": id }, "$expr": { "$and": checks } })
}

/// Finds the document only while all of it is what was shown. `$eq` calls 1 and 1.0 the same, so
/// this compares the types of the fields too, and for the values inside them the size.
fn whole(key: &[(String, Value)], before: &[(String, Value)]) -> Result<Document, EngineError> {
    check_id(key, before)?;
    let before = document(before)?;
    let types = before.values().map(|value| type_name(value.element_type()));
    let types: Vec<_> = types.collect();
    let bytes = encoded(&before)?.as_bytes().len();
    let bytes = i32::try_from(bytes).or_else(|_| unsupported("this document"))?;
    let types_now = doc! { "$map": {
        "input": { "$objectToArray": DOCUMENT }, "in": { "$type": "$$this.v" },
    } };
    let checks = [
        doc! { "$eq": [DOCUMENT, { "$literal": before }] },
        doc! { "$eq": [types_now, types] },
        doc! { "$eq": [{ "$bsonSize": DOCUMENT }, bytes] },
    ];
    Ok(doc! { ID: { "$eq": id(key)? }, "$expr": { "$and": checks } })
}

/// A filter on the field itself would also look inside arrays. This compares the whole value,
/// and its type, because 1 equals 1.0.
fn has_value(field: &Bson, before: &Value) -> Result<Bson, EngineError> {
    if *before == Value::Null {
        // Both look the same in the app
        return Ok(doc! { "$in": [{ "$type": field }, ["null", "missing"]] }.into());
    }
    let before = to_bson(before).map_err(|error| unfit(&error))?;
    let kind = type_name(before.element_type());
    Ok(doc! { "$and": [
        { "$eq": [{ "$type": field }, kind] },
        { "$eq": [field, { "$literal": before }] },
    ] }
    .into())
}

/// `$set` takes a number in a path as an index in an array, and as a name anywhere else. It
/// makes a field in an object, or where there is nothing yet, and fails on any other value.
fn field_at(path: &[String]) -> Bson {
    path.iter().fold(DOCUMENT.into(), |outer, name| {
        let field = |outer: &Bson| doc! { "$getField": { "field": name, "input": outer } };
        if outer.as_str() == Some(DOCUMENT) {
            return field(&outer).into();
        }
        let inner = doc! { "$cond": [
            { "$in": [{ "$type": OUTER }, ["object", "missing"]] },
            field(&OUTER.into()),
            NOWHERE,
        ] };
        let inner = match index(name) {
            Some(index) => doc! { "$cond": [
                { "$isArray": OUTER }, { "$arrayElemAt": [OUTER, index] }, inner,
            ] },
            None => inner,
        };
        doc! { "$let": { "vars": { "outer": outer }, "in": inner } }.into()
    })
}

fn index(name: &str) -> Option<i32> {
    let is_index = name.bytes().all(|byte| byte.is_ascii_digit());
    is_index.then(|| name.parse().ok())?
}

fn shell_text(value: &Bson) -> Result<String, EngineError> {
    let value = sent_value(value).map_err(|error| unfit(&error))?;
    to_shell_text(&value).map_err(|error| unfit(&error))
}

fn unfit(error: &ValueError) -> EngineError {
    EngineError::Unsupported(error.to_string())
}

fn unsupported<T>(what: &str) -> Result<T, EngineError> {
    Err(EngineError::Unsupported(what.to_owned()))
}
