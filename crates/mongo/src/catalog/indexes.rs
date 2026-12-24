use std::collections::HashMap;

use datawicket_core::catalog::Index;
use futures_util::future::try_join3;
use mongodb::bson::{RawDocument, RawDocumentBuf, doc};

use super::{
    error::{CatalogError, if_available},
    list::{as_whole_number, storage_stats, whole_number},
    namespace::Namespace,
    read::{Command, Reader},
};
use crate::value::shown;

/// The index on `_id`, which the server does not call unique although it is.
const ID_INDEX: &str = "_id_";
/// Not options that somebody chose.
const NOT_OPTIONS: [&str; 3] = ["v", "key", "ns"];

type ByName = HashMap<String, u64>;

pub(super) struct Indexed<'a> {
    pub namespace: &'a Namespace,
    /// The collection as a script would name it.
    pub in_shell: &'a str,
}

/// Which parts a user may see differs, so each one may be missing.
pub(super) async fn indexes(
    reader: Reader<'_>,
    of: Indexed<'_>,
) -> Result<Vec<Index>, CatalogError> {
    let namespace = of.namespace;
    let (listed, sizes, scans) = try_join3(
        async { if_available(list(reader, namespace).await) },
        async { if_available(sizes(reader, namespace).await) },
        async { if_available(scans(reader, namespace).await) },
    )
    .await?;
    let known = |numbers: &Option<ByName>, name: &str| numbers.as_ref()?.get(name).copied();
    let index = |listed: &RawDocumentBuf| {
        let name = listed.get_str("name").or(Err(CatalogError::Malformed))?;
        let definition = definition(listed, of.in_shell)?;
        reader.keep(definition.len())?;
        Ok(Index {
            name: name.to_owned(),
            definition,
            unique: name == ID_INDEX || listed.get_bool("unique").unwrap_or(false),
            size_bytes: known(&sizes, name),
            scans: known(&scans, name),
        })
    };
    listed.unwrap_or_default().iter().map(index).collect()
}

async fn list(
    reader: Reader<'_>,
    namespace: &Namespace,
) -> Result<Vec<RawDocumentBuf>, CatalogError> {
    let document = doc! { "listIndexes": &namespace.collection };
    let database = &namespace.database;
    reader.all(Command { database, document }).await
}

fn definition(listed: &RawDocument, in_shell: &str) -> Result<String, CatalogError> {
    let key = listed
        .get_document("key")
        .or(Err(CatalogError::Malformed))?;
    let mut options = RawDocumentBuf::new();
    for element in listed {
        let (name, value) = element.or(Err(CatalogError::Malformed))?;
        if !NOT_OPTIONS.contains(&name.as_str()) {
            options.append(name, value);
        }
    }
    Ok(format!(
        "{in_shell}.createIndex({}, {})",
        shown(key)?,
        shown(&options)?
    ))
}

async fn sizes(reader: Reader<'_>, namespace: &Namespace) -> Result<ByName, CatalogError> {
    let stats = storage_stats(namespace, "$storageStats.indexSizes");
    let shards = reader.all(stats).await?;
    let mut sizes = ByName::new();
    for shard in &shards {
        let Ok(indexes) = shard.get_document("stored") else {
            continue;
        };
        for index in indexes {
            let (name, size) = index.or(Err(CatalogError::Malformed))?;
            if let Some(size) = as_whole_number(size) {
                reader.keep(name.as_str().len())?;
                let all = sizes.entry(name.as_str().to_owned()).or_default();
                *all = all.saturating_add(size);
            }
        }
    }
    Ok(sizes)
}

/// One answer for each index on each server that has it.
async fn scans(reader: Reader<'_>, namespace: &Namespace) -> Result<ByName, CatalogError> {
    let document = doc! {
        "aggregate": &namespace.collection,
        "pipeline": [
            { "$indexStats": {} },
            { "$project": { "name": 1, "scans": "$accesses.ops" } },
        ],
        "cursor": {},
    };
    let database = &namespace.database;
    let used = reader.all(Command { database, document }).await?;
    let mut scans = ByName::new();
    for index in &used {
        let name = index.get_str("name").or(Err(CatalogError::Malformed))?;
        if let Some(count) = whole_number(index, "scans") {
            let all = scans.entry(name.to_owned()).or_default();
            *all = all.saturating_add(count);
        }
    }
    Ok(scans)
}
