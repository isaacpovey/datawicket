use std::{ops::ControlFlow, time::Duration};

use datawicket_core::catalog::{CatalogObject, ObjectKind, ObjectRef};
use futures_util::{StreamExt, TryStreamExt, future::try_join, stream};
use mongodb::bson::{RawBsonRef, RawDocument, doc};

use super::{
    Catalog,
    error::{CatalogError, if_available},
    namespace::{CollectionKind, Namespace, can_be_a_database},
    read::{Command, Reader},
};

/// Leaves some of the driver's connections to whoever else needs one.
pub(super) const AT_ONCE: usize = 3;
/// A server with thousands of collections shows the rest without a count or size.
pub(super) const STORAGE_LIMIT: Duration = Duration::from_secs(10);
const SERVER_DATABASES: [&str; 3] = ["admin", "config", "local"];
const SERVER_COLLECTIONS: &str = "system.";

pub(super) struct Listed {
    pub namespace: Namespace,
    pub kind: CollectionKind,
}

impl Catalog {
    pub(crate) async fn list(
        &self,
        reader: Reader<'_>,
    ) -> Result<Vec<CatalogObject>, CatalogError> {
        let databases = databases(reader).await?;
        let collections = collections_of(reader, &databases).await?;
        let storage = reader.within(STORAGE_LIMIT);
        let collections = stream::iter(collections)
            .map(|listed| with_storage(storage, listed))
            .buffered(AT_ONCE)
            .try_collect::<Vec<_>>()
            .await?;
        let databases = databases.into_iter().map(|name| CatalogObject {
            object: ObjectRef {
                kind: ObjectKind::Database,
                path: vec![name],
            },
            estimated_rows: None,
            size_bytes: None,
        });
        Ok(databases.chain(collections).collect())
    }
}

/// The ones this user has any right in, without the server's own.
pub(super) async fn databases(reader: Reader<'_>) -> Result<Vec<String>, CatalogError> {
    let document = doc! { "listDatabases": 1, "nameOnly": true, "authorizedDatabases": true };
    let database = "admin";
    let answer = reader.one(Command { database, document }).await?;
    let databases = answer
        .get_array("databases")
        .or(Err(CatalogError::Malformed))?;
    let mut names = Vec::new();
    for database in databases {
        let database = database.or(Err(CatalogError::Malformed))?;
        let name = database
            .as_document()
            .and_then(|it| it.get_str("name").ok())
            .filter(|name| can_be_a_database(name))
            .ok_or(CatalogError::Malformed)?;
        reader.keep(name.len())?;
        names.push(name.to_owned());
    }
    names.retain(|name| !SERVER_DATABASES.contains(&name.as_str()));
    names.sort();
    Ok(names)
}

pub(super) async fn collections_of(
    reader: Reader<'_>,
    databases: &[String],
) -> Result<Vec<Listed>, CatalogError> {
    let listings: Vec<_> = databases
        .iter()
        .map(|database| collections(reader, database))
        .collect();
    let collections = stream::iter(listings)
        .buffered(AT_ONCE)
        .try_collect::<Vec<_>>()
        .await?;
    Ok(collections.into_iter().flatten().collect())
}

pub(super) async fn collections(
    reader: Reader<'_>,
    database: &str,
) -> Result<Vec<Listed>, CatalogError> {
    let document = doc! { "listCollections": 1, "nameOnly": true, "authorizedCollections": true };
    let listed = reader.all(Command { database, document }).await?;
    let mut collections = Vec::new();
    for listed in &listed {
        let name = listed.get_str("name").or(Err(CatalogError::Malformed))?;
        let namespace = Namespace::named(database, name).ok_or(CatalogError::Malformed)?;
        let kind = CollectionKind::of(listed)?;
        collections.push(Listed { namespace, kind });
    }
    collections.retain(|listed| !listed.namespace.collection.starts_with(SERVER_COLLECTIONS));
    collections.sort_by(|left, right| left.namespace.collection.cmp(&right.namespace.collection));
    Ok(collections)
}

pub(super) async fn with_storage(
    reader: Reader<'_>,
    listed: Listed,
) -> Result<CatalogObject, CatalogError> {
    let Listed { namespace, kind } = listed;
    // The server would run a view, or read a whole time series, to count it
    let documents = async {
        match kind {
            CollectionKind::Collection => if_available(count(reader, &namespace).await),
            CollectionKind::View | CollectionKind::TimeSeries => Ok(None),
        }
    };
    let size = async {
        match kind {
            CollectionKind::Collection | CollectionKind::TimeSeries => {
                if_available(size(reader, &namespace).await)
            }
            CollectionKind::View => Ok(None),
        }
    };
    let (documents, size) = try_join(documents, size).await?;
    Ok(CatalogObject {
        object: namespace.object(kind.object()),
        estimated_rows: documents.flatten(),
        size_bytes: size.flatten(),
    })
}

async fn count(reader: Reader<'_>, namespace: &Namespace) -> Result<Option<u64>, CatalogError> {
    let document = doc! { "count": &namespace.collection };
    let database = &namespace.database;
    let answer = reader.one(Command { database, document }).await?;
    Ok(whole_number(&answer, "n"))
}

/// Documents and indexes on disk, from every shard.
async fn size(reader: Reader<'_>, namespace: &Namespace) -> Result<Option<u64>, CatalogError> {
    let mut size = Some(0_u64);
    let add = |shard: &RawDocument| {
        let more = whole_number(shard, "stored");
        size = size.zip(more).map(|(size, more)| size.saturating_add(more));
        ControlFlow::Continue(())
    };
    let stats = storage_stats(namespace, "$storageStats.totalSize");
    reader.each(stats, add).await?;
    Ok(size)
}

/// Has one answer for each shard, with what was asked for in `stored`.
pub(super) fn storage_stats<'a>(namespace: &'a Namespace, wanted: &str) -> Command<'a> {
    let document = doc! {
        "aggregate": &namespace.collection,
        "pipeline": [
            { "$collStats": { "storageStats": {} } },
            { "$project": { "stored": wanted } },
        ],
        "cursor": {},
    };
    let database = &namespace.database;
    Command { database, document }
}

pub(super) fn whole_number(document: &RawDocument, name: &str) -> Option<u64> {
    as_whole_number(document.get(name).ok()??)
}

pub(super) fn as_whole_number(value: RawBsonRef<'_>) -> Option<u64> {
    let number = value.as_i64().or_else(|| value.as_i32().map(i64::from))?;
    u64::try_from(number).ok()
}
