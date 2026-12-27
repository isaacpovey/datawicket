use std::collections::HashMap;

use datawicket_core::catalog::{Enforces, Index, IndexKey, Scans};
use futures_util::future::try_join3;
use mongodb::bson::{RawBsonRef, RawDocument, RawDocumentBuf, doc};

use super::{
    error::{CatalogError, if_available},
    list::{as_whole_number, storage_stats, whole_number},
    namespace::Namespace,
    read::{Command, Reader},
};
use crate::value::{shown, utc};

/// The index on `_id`, which the server does not call unique although it is.
const ID_INDEX: &str = "_id_";
const ID: &str = "_id";
/// Not options that somebody chose.
const NOT_OPTIONS: [&str; 3] = ["v", "key", "ns"];
/// Options that are shown on their own.
const NAME: &str = "name";
const UNIQUE: &str = "unique";
/// What the server calls the two parts of a key that stand for the fields of a text index.
const WORDS: &str = "_fts";
const WEIGHT: &str = "_ftsx";
const ALL_FIELDS: &str = "$**";

type ByName<T> = HashMap<String, T>;

pub(super) struct Indexed<'a> {
    pub namespace: &'a Namespace,
    /// The collection as a script would name it.
    pub in_shell: &'a str,
}

/// Which parts a user may see differs, so each one may be missing. `None` without a list of them.
pub(super) async fn indexes(
    reader: Reader<'_>,
    of: Indexed<'_>,
) -> Result<Option<Vec<Index>>, CatalogError> {
    let namespace = of.namespace;
    let (listed, sizes, scans) = try_join3(
        async { if_available(list(reader, namespace).await) },
        async { if_available(sizes(reader, namespace).await) },
        async { if_available(scans(reader, namespace).await) },
    )
    .await?;
    let index = |listed: &RawDocumentBuf| {
        let name = listed.get_str(NAME).or(Err(CatalogError::Malformed))?;
        let key = listed
            .get_document("key")
            .or(Err(CatalogError::Malformed))?;
        let definition = definition((key, &options(listed, &[])?), of.in_shell)?;
        let summary = summary(key, &options(listed, &[NAME, UNIQUE])?)?;
        reader.keep(definition.len() + summary.len())?;
        Ok(Index {
            name: name.to_owned(),
            definition,
            summary,
            keys: keys((key, listed), reader)?,
            enforces: (name == ID_INDEX || listed.get_bool(UNIQUE).unwrap_or(false))
                .then_some(Enforces::UniqueValues),
            usable: !listed.get_bool("hidden").unwrap_or(false),
            partial: listed
                .get_document("partialFilterExpression")
                .is_ok_and(|filter| !filter.is_empty()),
            size_bytes: sizes.as_ref().and_then(|sizes| sizes.get(name).copied()),
            scans: scans.as_ref().and_then(|scans| scans.get(name).copied()),
        })
    };
    let indexes = listed.map(|listed| listed.iter().map(index).collect());
    indexes.transpose()
}

async fn list(
    reader: Reader<'_>,
    namespace: &Namespace,
) -> Result<Vec<RawDocumentBuf>, CatalogError> {
    let document = doc! { "listIndexes": &namespace.collection };
    let database = &namespace.database;
    reader.all(Command { database, document }).await
}

fn options(listed: &RawDocument, except: &[&str]) -> Result<RawDocumentBuf, CatalogError> {
    let mut options = RawDocumentBuf::new();
    for element in listed {
        let (name, value) = element.or(Err(CatalogError::Malformed))?;
        if !NOT_OPTIONS.contains(&name.as_str()) && !except.contains(&name.as_str()) {
            options.append(name, value);
        }
    }
    Ok(options)
}

fn definition(
    (key, options): (&RawDocument, &RawDocument),
    in_shell: &str,
) -> Result<String, CatalogError> {
    let (key, options) = (shown(key)?, shown(options)?);
    Ok(format!("{in_shell}.createIndex({key}, {options})"))
}

fn summary(key: &RawDocument, options: &RawDocument) -> Result<String, CatalogError> {
    let key = shown(key)?;
    match options.is_empty() {
        true => Ok(key),
        false => Ok(format!("{key} {}", shown(options)?)),
    }
}

fn keys(
    (key, listed): (&RawDocument, &RawDocument),
    reader: Reader<'_>,
) -> Result<Vec<IndexKey>, CatalogError> {
    let weights = listed.get_document("weights").ok();
    let mut keys = Vec::new();
    for part in key {
        let (name, _) = part.or(Err(CatalogError::Malformed))?;
        match (name.as_str(), weights) {
            (WORDS, Some(weights)) => keys.push(text(weights)?),
            (WEIGHT, Some(_)) => {}
            (ALL_FIELDS, _) => keys.push(all_fields(listed, reader)?),
            (name, _) => keys.push(match name.strip_suffix(".$**") {
                Some(inside) => IndexKey::Wildcard {
                    only: vec![inside.to_owned()],
                    except: vec![],
                },
                None => IndexKey::Field(name.to_owned()),
            }),
        }
    }
    Ok(keys)
}

fn text(weights: &RawDocument) -> Result<IndexKey, CatalogError> {
    let names = weights.into_iter().map(|weight| match weight {
        Ok((name, _)) => Ok(name.as_str().to_owned()),
        Err(_) => Err(CatalogError::Malformed),
    });
    let names = names.collect::<Result<Vec<_>, _>>()?;
    let has_all = names.iter().any(|name| name == ALL_FIELDS);
    Ok(IndexKey::Text(if has_all { vec![] } else { names }))
}

/// The projection names fields as `{ "a.b": 1 }` or as `{ a: { b: 1 } }`, whichever somebody wrote.
fn all_fields(listed: &RawDocument, reader: Reader<'_>) -> Result<IndexKey, CatalogError> {
    let (mut only, mut except) = (vec![], vec![]);
    let projection = listed.get_document("wildcardProjection").ok();
    let mut left: Vec<_> = projection
        .map(|it| (String::new(), it))
        .into_iter()
        .collect();
    while let Some((inside, projection)) = left.pop() {
        for field in projection {
            let (name, value) = field.or(Err(CatalogError::Malformed))?;
            // Each one repeats the names around it
            reader.keep(inside.len() + name.as_str().len())?;
            let path = format!("{inside}{}", name.as_str());
            // Unlike the others, it can be the only one that is in or out
            if path == ID {
                continue;
            }
            if let RawBsonRef::Document(fields) = value {
                left.push((path + ".", fields));
                continue;
            }
            let is_out = matches!(value, RawBsonRef::Boolean(false) | RawBsonRef::Double(0.))
                || as_whole_number(value) == Some(0);
            match is_out {
                true => except.push(path),
                false => only.push(path),
            }
        }
    }
    Ok(IndexKey::Wildcard { only, except })
}

async fn sizes(reader: Reader<'_>, namespace: &Namespace) -> Result<ByName<u64>, CatalogError> {
    let stats = storage_stats(namespace, "$storageStats.indexSizes");
    let shards = reader.all(stats).await?;
    let mut sizes = ByName::<u64>::new();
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
async fn scans(reader: Reader<'_>, namespace: &Namespace) -> Result<ByName<Scans>, CatalogError> {
    let document = doc! {
        "aggregate": &namespace.collection,
        "pipeline": [
            { "$indexStats": {} },
            { "$project": { "name": 1, "scans": "$accesses.ops", "since": "$accesses.since" } },
        ],
        "cursor": {},
    };
    let database = &namespace.database;
    let used = reader.all(Command { database, document }).await?;
    let mut scans = ByName::<Scans>::new();
    for index in &used {
        let name = index.get_str("name").or(Err(CatalogError::Malformed))?;
        if let Some(count) = whole_number(index, "scans") {
            let since = index.get_datetime("since").ok().and_then(utc);
            let one = Scans { count, since };
            scans
                .entry(name.to_owned())
                .and_modify(|all| *all = both(*all, one))
                .or_insert(one);
        }
    }
    Ok(scans)
}

/// Only since the later date did both of them count.
fn both(one: Scans, other: Scans) -> Scans {
    Scans {
        count: one.count.saturating_add(other.count),
        since: one
            .since
            .zip(other.since)
            .map(|(one, other)| one.max(other)),
    }
}

#[cfg(test)]
mod tests {
    use mongodb::{Client, bson::Document, options::ClientOptions};

    use super::{super::read::Call, *};

    #[tokio::test]
    async fn a_projection_cannot_grow_beyond_the_answer() {
        let paths = |count: u32| {
            let inside: Document = (0..count).map(|it| (it.to_string(), true.into())).collect();
            let outer = "x".repeat(1024 * 1024);
            let listed = doc! { "wildcardProjection": { outer: inside } };
            let listed = RawDocumentBuf::try_from(&listed).unwrap();
            let call = Call::on((
                Client::with_options(ClientOptions::default()).unwrap(),
                None,
            ));
            all_fields(&listed, call.reader())
        };
        assert!(paths(3).is_ok());
        let too_many = paths(100);
        assert!(matches!(too_many, Err(CatalogError::AnswerTooLarge)));
    }
}
