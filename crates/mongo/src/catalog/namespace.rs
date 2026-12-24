use std::fmt::{self, Display, Formatter};

use datawicket_core::catalog::{ObjectKind, ObjectRef};
use mongodb::bson::{RawDocument, RawDocumentBuf, doc};

use super::{
    error::CatalogError,
    read::{Command, Reader},
};
use crate::value::quoted;

/// The server allows no longer ones. The second is for both names with a dot between them.
const MAX_DATABASE_BYTES: usize = 64;
const MAX_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Namespace {
    pub database: String,
    pub collection: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CollectionKind {
    Collection,
    View,
    TimeSeries,
}

impl CollectionKind {
    pub(super) fn of(listed: &RawDocument) -> Result<Self, CatalogError> {
        match listed.get_str("type") {
            Ok("view") => Ok(Self::View),
            Ok("timeseries") => Ok(Self::TimeSeries),
            Ok("collection") => Ok(Self::Collection),
            Ok(_) | Err(_) => Err(CatalogError::Malformed),
        }
    }

    pub(super) fn object(self) -> ObjectKind {
        match self {
            Self::View => ObjectKind::View,
            Self::Collection | Self::TimeSeries => ObjectKind::Collection,
        }
    }
}

impl Namespace {
    pub(super) fn of(object: &ObjectRef) -> Result<Self, CatalogError> {
        match object.kind {
            ObjectKind::Collection | ObjectKind::View => {}
            ObjectKind::Database
            | ObjectKind::Schema
            | ObjectKind::Table
            | ObjectKind::MaterializedView
            | ObjectKind::Function
            | ObjectKind::Type => return Err(CatalogError::NotDescribed),
        }
        let [database, collection] = object.path.as_slice() else {
            return Err(CatalogError::NotDescribed);
        };
        Self::named(database, collection).ok_or(CatalogError::Missing)
    }

    /// `None` when no server can have it.
    pub(super) fn named(database: &str, collection: &str) -> Option<Self> {
        let named = Self {
            database: database.to_owned(),
            collection: collection.to_owned(),
        };
        named.fits().then_some(named)
    }

    /// Whether a server can have names this long.
    pub(crate) fn fits(&self) -> bool {
        can_be_a_database(&self.database)
            && self.database.len() + ".".len() + self.collection.len() <= MAX_BYTES
    }

    pub(crate) fn object(&self, kind: ObjectKind) -> ObjectRef {
        ObjectRef {
            kind,
            path: vec![self.database.clone(), self.collection.clone()],
        }
    }

    /// As in a script. `db.stats` is a method, so a collection is never written like that.
    pub(crate) fn in_shell(&self, default_database: &str) -> String {
        let database = ShellDatabase {
            name: &self.database,
            default: default_database,
        };
        format!("{database}.getCollection({})", quoted(&self.collection))
    }

    /// What anyone who may read it can ask, unlike [`Self::options`].
    pub(super) async fn kind(&self, reader: Reader<'_>) -> Result<CollectionKind, CatalogError> {
        let document = doc! {
            "listCollections": 1,
            "filter": { "name": &self.collection },
            "nameOnly": true,
            "authorizedCollections": true,
        };
        let database = &self.database;
        let listed = reader.all(Command { database, document }).await?;
        CollectionKind::of(listed.first().ok_or(CatalogError::Missing)?)
    }

    /// The answer of `listCollections` with everything the collection was made with.
    pub(super) async fn options(&self, reader: Reader<'_>) -> Result<RawDocumentBuf, CatalogError> {
        let document = doc! { "listCollections": 1, "filter": { "name": &self.collection } };
        let database = &self.database;
        let mut listed = reader.all(Command { database, document }).await?;
        listed.pop().ok_or(CatalogError::Missing)
    }
}

pub(crate) fn can_be_a_database(name: &str) -> bool {
    name.len() <= MAX_DATABASE_BYTES
}

/// A database as a script names it, where `db` is the default one.
pub(crate) struct ShellDatabase<'a> {
    pub name: &'a str,
    pub default: &'a str,
}

impl Display for ShellDatabase<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.name == self.default {
            true => f.write_str("db"),
            false => write!(f, "db.getSiblingDB({})", quoted(self.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::rawdoc;

    use super::*;

    #[test]
    fn a_kind_that_is_not_known_is_refused() {
        let kind = |name: &str| CollectionKind::of(&rawdoc! { "type": name }).ok();
        assert_eq!(kind("collection"), Some(CollectionKind::Collection));
        assert_eq!(kind("timeseries"), Some(CollectionKind::TimeSeries));
        assert_eq!(kind("view"), Some(CollectionKind::View));
        assert_eq!(kind("new"), None);
    }

    #[test]
    fn names_that_no_server_can_have_are_refused() {
        let is_name = |database: usize, collection: usize| {
            Namespace::named(&"d".repeat(database), &"c".repeat(collection)).is_some()
        };
        assert!(is_name(64, 190));
        assert!(!is_name(64, 191));
        assert!(is_name(1, 253));
        assert!(!is_name(65, 1));
    }
}
