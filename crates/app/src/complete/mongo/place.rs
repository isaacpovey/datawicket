use datawicket_mongo::ScriptObject;

use super::{
    catalog::kind,
    offer::{Offer, Offers, is_member_of_all},
    operators::{
        ACCUMULATOR, ADDED, CONDITION, EXPRESSION, FILTER, ITEM_FILTER, LOOKUP, STAGE, UNWIND,
        UPDATE, UPDATE_STAGE,
    },
    reader::{Documents, Reader, Type},
    role::{Role, documents_in},
    shape::{Part, Path, Shape, Through},
    tree::Id,
    word::{Quoted, Word},
};

impl Reader<'_> {
    /// What fits at a place in the script, best first where nothing else decides.
    pub fn offers(&self, place: Id, word: &Word<'_>) -> Offers {
        let above = self.tree.parent(place);
        let object = above.and_then(|above| self.tree.child(above, "object"));
        if let Some(object) = object.filter(|_| self.tree.is_child(place, "property")) {
            return self.members(&self.type_of(object));
        }
        if let Some(object) = object.filter(|_| word.quoted.is_some()) {
            return self.names_in(&self.type_of(object));
        }
        let is_key = self.tree.is_child(place, "key")
            || self.tree.kind(place) == "shorthand_property_identifier";
        match is_key {
            true if word.can_be_key => keys(&self.role(place)),
            true => Offers::default(),
            false => self.values((place, &self.role(place)), word.quoted.as_ref()),
        }
    }

    /// Behind a dot.
    fn members(&self, object: &Type) -> Offers {
        let methods = |object: ScriptObject| object.methods().map(Offer::method);
        match object {
            Type::Database(database) => {
                let collections = self.world.catalog.collections(database);
                let collections = collections
                    .map(|(name, it)| Offer::collection((name, kind(it)), ScriptObject::Database));
                collections.chain(methods(ScriptObject::Database)).collect()
            }
            Type::Collection { database, name } => {
                let inside = self
                    .world
                    .catalog
                    .collections(database)
                    .filter_map(|(it, object)| {
                        let rest = it.strip_prefix(name.as_str())?.strip_prefix('.')?;
                        Some(Offer::collection(
                            (rest, kind(object)),
                            ScriptObject::Collection,
                        ))
                    });
                methods(ScriptObject::Collection).chain(inside).collect()
            }
            Type::Cursor(_) => methods(ScriptObject::Cursor).collect(),
            Type::Value(part) => fields(part.document(Through::Objects), |shape| {
                let paths = shape.paths(Through::Objects);
                paths.iter().map(Offer::member).collect()
            }),
            Type::Unknown => Offers::default(),
        }
    }

    /// Between brackets.
    fn names_in(&self, object: &Type) -> Offers {
        match object {
            Type::Database(database) => {
                let collections = self.world.catalog.collections(database);
                // The others need `getCollection`, as behind a dot
                let named = collections.filter(|(name, _)| {
                    !ScriptObject::Database.has(name) && !is_member_of_all(name)
                });
                let offers = named.map(|(name, object)| Offer::place((name, kind(object))));
                offers.collect()
            }
            Type::Value(part) => fields(part.document(Through::Objects), |shape| {
                let paths = shape.paths(Through::Objects);
                let direct = paths.iter().filter(|path| path.names.len() == 1);
                direct.map(|path| Offer::path(path, "")).collect()
            }),
            Type::Collection { .. } | Type::Cursor(_) | Type::Unknown => Offers::default(),
        }
    }

    fn collection_names(&self, database: &str) -> Offers {
        let collections = self.world.catalog.collections(database);
        collections
            .map(|(name, object)| Offer::place((name, kind(object))))
            .collect()
    }

    fn values(&self, (place, role): (Id, &Role), quoted: Option<&Quoted<'_>>) -> Offers {
        match role {
            Role::Condition(part) | Role::Value(part) | Role::Added(part) => {
                let values = part.values.iter();
                values
                    .filter_map(|value| Offer::value(value, quoted))
                    .collect()
            }
            Role::Expression(documents) | Role::Path(documents) | Role::Unwind(documents) => {
                paths(documents, |path| Offer::path(path, "$"))
            }
            Role::FieldName(documents) => paths(documents, |path| Offer::path(path, "")),
            Role::CollectionName => match self.database_around(place) {
                Some(database) => self.collection_names(&database),
                None => Offers::default(),
            },
            Role::DatabaseName => {
                let databases = self.world.catalog.databases();
                databases
                    .map(|name| Offer::place((name, "database")))
                    .collect()
            }
            Role::Other
            | Role::Filter(_)
            | Role::ItemFilter(_)
            | Role::Update(_)
            | Role::Change(..)
            | Role::Pipeline(_)
            | Role::Stage(_)
            | Role::UpdateStage(_)
            | Role::Sort(_)
            | Role::IndexKeys(_)
            | Role::Projection(_)
            | Role::Computed(_)
            | Role::Group(_)
            | Role::Accumulator(_)
            | Role::Lookup(..)
            | Role::Facet(_)
            | Role::ReplaceRoot(_)
            | Role::Options(_) => Offers::default(),
        }
    }
}

/// The names that an object can have.
fn keys(role: &Role) -> Offers {
    match role {
        Role::Filter(documents) => paths(documents, Offer::key).and(operators(FILTER)),
        Role::ItemFilter(documents) => paths(documents, Offer::key).and(operators(ITEM_FILTER)),
        Role::Sort(documents)
        | Role::IndexKeys(documents)
        | Role::Projection(documents)
        | Role::Computed(documents)
        | Role::Change(documents, _) => paths(documents, Offer::key),
        Role::Condition(_) => operators(CONDITION).collect(),
        Role::Value(part) => names(part),
        Role::Added(part) => names(part).and(operators(ADDED)),
        Role::Update(_) => operators(UPDATE).collect(),
        Role::Stage(_) => operators(STAGE).collect(),
        Role::UpdateStage(_) => operators(UPDATE_STAGE).collect(),
        Role::Group(_) => operators("_id").collect(),
        Role::Accumulator(_) => operators(ACCUMULATOR).collect(),
        Role::Expression(_) => operators(EXPRESSION).collect(),
        Role::Lookup(..) => operators(LOOKUP).collect(),
        Role::Unwind(_) => operators(UNWIND).collect(),
        Role::Other
        | Role::Pipeline(_)
        | Role::Path(_)
        | Role::Facet(_)
        | Role::ReplaceRoot(_)
        | Role::FieldName(_)
        | Role::Options(_)
        | Role::CollectionName
        | Role::DatabaseName => Offers::default(),
    }
}

fn operators(names: &'static str) -> impl Iterator<Item = Offer> {
    names.split_whitespace().map(Offer::operator)
}

/// The fields that a path with dots can reach.
fn paths(documents: &Documents, offer: impl Fn(&Path<'_>) -> Offer) -> Offers {
    fields(documents.as_ref(), |shape| {
        let paths = shape.paths(Through::Arrays);
        let can_be_reached = |path: &&Path<'_>| {
            let mut names = path.names.iter();
            names.all(|name| !name.is_empty() && !name.contains('.') && !name.starts_with('$'))
        };
        paths.iter().filter(can_be_reached).map(offer).collect()
    })
}

/// The fields of the documents that a field holds, one by one.
fn names(part: &Part) -> Offers {
    fields(documents_in(part).as_ref(), |shape| {
        let paths = shape.paths(Through::Objects);
        let direct = paths.iter().filter(|path| path.names.len() == 1);
        direct.map(Offer::key).collect()
    })
}

fn fields(
    documents: Option<&std::sync::Arc<Shape>>,
    offers: impl FnOnce(&Shape) -> Vec<Offer>,
) -> Offers {
    let Some(shape) = documents else {
        return Offers::default();
    };
    Offers {
        list: offers(shape),
        origin: shape.origin.clone(),
    }
}
