use datawicket_core::catalog::{ObjectKind, ObjectRef};
use mongodb::bson::{RawDocumentBuf, doc};

use super::{error::CatalogError, read::Reader};
use crate::value::quoted;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Namespace {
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
    pub(super) fn of(listed: &RawDocumentBuf) -> Result<Self, CatalogError> {
        match listed.get_str("type") {
            Ok("view") => Ok(Self::View),
            Ok("timeseries") => Ok(Self::TimeSeries),
            Ok(_) => Ok(Self::Collection),
            Err(_) => Err(CatalogError::Malformed),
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
        match (object.kind, object.path.as_slice()) {
            (ObjectKind::Collection | ObjectKind::View, [database, collection]) => Ok(Self {
                database: database.clone(),
                collection: collection.clone(),
            }),
            _ => Err(CatalogError::NotDescribed),
        }
    }

    pub(super) fn object(&self, kind: ObjectKind) -> ObjectRef {
        ObjectRef {
            kind,
            path: vec![self.database.clone(), self.collection.clone()],
        }
    }

    /// As in a script. `db.stats` is a method, so a collection is never written like that.
    pub(super) fn in_shell(&self, default_database: &str) -> String {
        let database = shell_database(&self.database, default_database);
        format!("{database}.getCollection({})", quoted(&self.collection))
    }

    /// What anyone who may read it can ask, unlike [`Self::options`].
    pub(super) async fn kind(&self, reader: Reader<'_>) -> Result<CollectionKind, CatalogError> {
        let command = doc! {
            "listCollections": 1,
            "filter": { "name": &self.collection },
            "nameOnly": true,
            "authorizedCollections": true,
        };
        let listed = reader.all(&self.database, command).await?;
        CollectionKind::of(listed.first().ok_or(CatalogError::Missing)?)
    }

    /// The answer of `listCollections` with everything the collection was made with.
    pub(super) async fn options(&self, reader: Reader<'_>) -> Result<RawDocumentBuf, CatalogError> {
        let command = doc! { "listCollections": 1, "filter": { "name": &self.collection } };
        let mut listed = reader.all(&self.database, command).await?;
        listed.pop().ok_or(CatalogError::Missing)
    }
}

pub(super) fn shell_database(database: &str, default_database: &str) -> String {
    match database == default_database {
        true => "db".to_owned(),
        false => format!("db.getSiblingDB({})", quoted(database)),
    }
}
