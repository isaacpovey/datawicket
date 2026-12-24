use datawicket_js::{HostClass, ITERATION_METHODS, Method};

use super::{
    collection::{self, COLLECTION},
    cursor::{self, CURSOR},
    database::{self, DATABASE},
};

/// The objects that a script starts from and gets back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptObject {
    Database,
    Collection,
    Cursor,
}

impl ScriptObject {
    /// The methods that work here. Those of mongosh that do not are left out.
    pub fn methods(self) -> impl Iterator<Item = &'static Method> {
        let instead_of = match self {
            Self::Database => database::instead_of,
            Self::Collection => collection::instead_of,
            Self::Cursor => cursor::instead_of,
        };
        let iteration = self.class().next_item.map(|_| &ITERATION_METHODS);
        let methods = self.class().methods.iter();
        methods
            .filter(move |method| instead_of(method.name).is_none())
            .chain(iteration.into_iter().flatten())
    }

    /// Whether a name behind a dot is a method, also one that does not work here. Behind a
    /// database or a collection, any other name is a collection.
    pub fn has(self, name: &str) -> bool {
        self.class()
            .methods
            .iter()
            .any(|method| method.name == name)
    }

    fn class(self) -> &'static HostClass {
        match self {
            Self::Database => &DATABASE,
            Self::Collection => &COLLECTION,
            Self::Cursor => &CURSOR,
        }
    }
}
