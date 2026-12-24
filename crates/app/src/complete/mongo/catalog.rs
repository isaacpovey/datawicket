use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use datawicket_core::catalog::{CompletionData, ObjectKind, ObjectRef};

use super::shape::Shape;

/// The names on one connection.
#[derive(Debug, Default)]
pub struct Catalog {
    databases: BTreeMap<String, BTreeMap<String, ObjectRef>>,
}

/// What was found out about the fields of some collections. `None` for one that has nothing to
/// say, because it is empty or may not be read.
pub type Samples = HashMap<ObjectRef, Option<Arc<Shape>>>;

/// What a script can be compared with.
pub struct World<'a> {
    pub catalog: &'a Catalog,
    pub samples: &'a Samples,
    /// What `db` means.
    pub database: &'a str,
    /// The collections that a sample would have helped with.
    pub unsampled: RefCell<BTreeSet<ObjectRef>>,
}

impl Catalog {
    pub fn new(found: CompletionData) -> Self {
        let mut databases: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for object in found.objects.into_iter().map(|found| found.object) {
            if let [database, collection] = object.path.as_slice() {
                let collections = databases.entry(database.clone()).or_default();
                collections.insert(collection.clone(), object);
            }
        }
        Self { databases }
    }

    pub fn databases(&self) -> impl Iterator<Item = &str> {
        self.databases.keys().map(String::as_str)
    }

    pub fn collections(&self, database: &str) -> impl Iterator<Item = (&str, &ObjectRef)> {
        let collections = self.databases.get(database).into_iter().flatten();
        collections.map(|(name, object)| (name.as_str(), object))
    }

    fn collection(&self, database: &str, name: &str) -> Option<&ObjectRef> {
        self.databases.get(database)?.get(name)
    }
}

pub fn kind(object: &ObjectRef) -> &'static str {
    match object.kind {
        ObjectKind::View => "view",
        ObjectKind::Collection
        | ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::Table
        | ObjectKind::MaterializedView
        | ObjectKind::Function
        | ObjectKind::Type => "collection",
    }
}

impl World<'_> {
    /// The documents in a collection, once they were sampled.
    pub fn documents(&self, (database, collection): (&str, &str)) -> Option<Arc<Shape>> {
        let object = self.catalog.collection(database, collection)?;
        match self.samples.get(object) {
            Some(shape) => shape.clone(),
            None => {
                self.unsampled.borrow_mut().insert(object.clone());
                None
            }
        }
    }
}
