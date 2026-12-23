//! What the server runs when somebody reads a view.

use std::collections::{BTreeMap, BTreeSet};

use datawicket_core::catalog::ObjectRef;
use mongodb::bson::{Bson, Document, RawDocument, RawDocumentBuf, doc};

use super::{
    error::{CatalogError, if_available},
    namespace::{CollectionKind, Namespace},
    read::{Command, Reader},
};
use crate::{
    script::only_reads,
    value::{to_bson, to_value},
};

/// The server follows views no deeper.
const MAX_LEVELS: usize = 20;
/// Of all pipelines that one view leads to. Nobody writes this much by hand.
const MAX_BYTES: usize = 1024 * 1024;
/// These read a collection that may be a view too.
const READS_ANOTHER: [&str; 3] = ["$graphLookup", "$lookup", "$unionWith"];
/// How those name the collection, and the database if it is a different one.
const COLLECTION: [&str; 2] = ["from", "coll"];
const DATABASE: &str = "db";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JavaScript {
    Absent,
    /// It is there, or nobody can say.
    Possible,
}

type Names = BTreeSet<String>;

struct Views<'a> {
    database: &'a str,
    names: Names,
}

/// Whether reading this makes the server run JavaScript, which it does without a time limit.
/// Only a view takes another command to find out.
pub(super) async fn javascript(
    reader: Reader<'_>,
    namespace: &Namespace,
    kind: CollectionKind,
) -> Result<JavaScript, CatalogError> {
    match kind {
        CollectionKind::Collection | CollectionKind::TimeSeries => Ok(JavaScript::Absent),
        CollectionKind::View => {
            let views = Views {
                database: &namespace.database,
                names: Names::from([namespace.collection.clone()]),
            };
            let found = if_available(in_views(reader, views).await)?;
            Ok(found.unwrap_or(JavaScript::Possible))
        }
    }
}

/// The same for everything that one command reads. It takes a command for each database to see
/// whether there are views, and no more when there are none.
pub(crate) async fn javascript_in_any(
    reader: Reader<'_>,
    read: &[ObjectRef],
) -> Result<JavaScript, CatalogError> {
    let mut databases = BTreeMap::<&str, Names>::new();
    for object in read {
        if let [database, name] = object.path.as_slice() {
            databases.entry(database).or_default().insert(name.clone());
        }
    }
    for (database, names) in databases {
        let read = Views { database, names };
        match if_available(in_views_among(reader, read).await)? {
            Some(JavaScript::Absent) => {}
            Some(JavaScript::Possible) | None => return Ok(JavaScript::Possible),
        }
    }
    Ok(JavaScript::Absent)
}

async fn in_views_among(reader: Reader<'_>, read: Views<'_>) -> Result<JavaScript, CatalogError> {
    let document = doc! {
        "listCollections": 1,
        "filter": { "name": { "$in": Vec::from_iter(read.names) } },
        "nameOnly": true,
        "authorizedCollections": true,
    };
    let database = read.database;
    let listed = reader.all(Command { database, document }).await?;
    let mut names = Names::new();
    for listed in listed {
        if CollectionKind::of(&listed)? == CollectionKind::View {
            let name = listed.get_str("name").or(Err(CatalogError::Malformed))?;
            names.insert(name.to_owned());
        }
    }
    match names.is_empty() {
        true => Ok(JavaScript::Absent),
        false => in_views(reader, Views { database, names }).await,
    }
}

async fn in_views(reader: Reader<'_>, views: Views<'_>) -> Result<JavaScript, CatalogError> {
    let Views { database, names } = views;
    let mut new = Vec::from_iter(names);
    let mut seen = Names::new();
    let mut bytes = 0;
    for _ in 0..=MAX_LEVELS {
        seen.extend(new.iter().cloned());
        let document = doc! { "listCollections": 1, "filter": { "name": { "$in": new } } };
        let listed = reader.all(Command { database, document }).await?;
        bytes += listed.iter().map(|it| it.as_bytes().len()).sum::<usize>();
        let all_read = (bytes <= MAX_BYTES).then(|| all_read_by(&listed)).flatten();
        let Some(read) = all_read else {
            return Ok(JavaScript::Possible);
        };
        new = Vec::from_iter(&read - &seen);
        if new.is_empty() {
            return Ok(JavaScript::Absent);
        }
    }
    Ok(JavaScript::Possible)
}

fn all_read_by(listed: &[RawDocumentBuf]) -> Option<Names> {
    let read = listed.iter().map(|listed| read_by(listed));
    Some(
        read.collect::<Option<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect(),
    )
}

/// What a listed collection reads in its place. `None` when it runs JavaScript, or when what it
/// reads is not clear.
fn read_by(listed: &RawDocument) -> Option<Names> {
    let kind = CollectionKind::of(listed).ok()?;
    if kind != CollectionKind::View {
        return Some(Names::new());
    }
    let options = listed.get_document("options").ok()?;
    let options = to_bson(&to_value(options.into()).ok()?).ok()?;
    let options = options.as_document()?;
    if !only_reads(options) {
        return None;
    }
    let mut names = Names::from([options.get_str("viewOn").ok()?.to_owned()]);
    options.get_array("pipeline").ok()?;
    add_all(&mut names, options)?;
    Some(names)
}

fn add_all(names: &mut Names, document: &Document) -> Option<()> {
    for (name, value) in document {
        if READS_ANOTHER.contains(&name.as_str()) {
            add_source(names, value)?;
        }
        add_inside(names, value)?;
    }
    Some(())
}

fn add_inside(names: &mut Names, value: &Bson) -> Option<()> {
    if let Some(document) = value.as_document() {
        add_all(names, document)?;
    }
    for item in value.as_array().into_iter().flatten() {
        add_inside(names, item)?;
    }
    Some(())
}

/// `None` when this names no collection in the same database.
fn add_source(names: &mut Names, stage: &Bson) -> Option<()> {
    if let Some(name) = stage.as_str() {
        names.insert(name.to_owned());
        return Some(());
    }
    let stage = stage.as_document()?;
    if stage.contains_key(DATABASE) {
        return None;
    }
    for name in COLLECTION.iter().filter_map(|name| stage.get(name)) {
        names.insert(name.as_str()?.to_owned());
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{Array, bson, rawdoc};

    use super::*;

    fn view(pipeline: Bson) -> RawDocumentBuf {
        let options = doc! { "viewOn": "carts", "pipeline": pipeline };
        let listed = doc! { "name": "a", "type": "view", "options": options };
        RawDocumentBuf::try_from(&listed).unwrap()
    }

    fn names(names: &[&str]) -> Option<Names> {
        Some(names.iter().map(|name| (*name).to_owned()).collect())
    }

    #[test]
    fn every_collection_that_a_view_reads_is_found() {
        for (pipeline, read) in [
            (bson!([]), &["carts"][..]),
            (bson!([{ "$match": { "from": "a" } }]), &["carts"]),
            (bson!([{ "$lookup": { "from": "a" } }]), &["a", "carts"]),
            (
                bson!([{ "$lookup": { "pipeline": [{ "$documents": [] }] } }]),
                &["carts"],
            ),
            (
                bson!([{ "$graphLookup": { "from": "a" } }]),
                &["a", "carts"],
            ),
            (bson!([{ "$unionWith": "a" }]), &["a", "carts"]),
            (
                bson!([
                    { "$facet": { "x": [{ "$unionWith": { "coll": "a", "pipeline": [
                        { "$lookup": { "from": "b" } },
                    ] } }] } },
                ]),
                &["a", "b", "carts"],
            ),
        ] {
            assert_eq!(read_by(&view(pipeline.clone())), names(read), "{pipeline}");
        }
        let collection = rawdoc! { "name": "carts", "type": "collection", "options": {} };
        assert_eq!(read_by(&collection), names(&[]));
    }

    #[test]
    fn what_is_not_clear_may_run_javascript() {
        let deep = (0..300).fold(Bson::Array(Array::new()), |inside, _| bson!([inside]));
        for pipeline in [
            bson!([{ "$set": { "a": { "$function": {} } } }]),
            bson!([{ "$group": { "a": { "$accumulator": {} } } }]),
            bson!([{ "$lookup": { "from": { "db": "other", "coll": "a" } } }]),
            bson!([{ "$unionWith": { "db": "other", "coll": "a" } }]),
            bson!([{ "$unionWith": 1 }]),
            Bson::Null,
            deep,
        ] {
            assert_eq!(read_by(&view(pipeline.clone())), None, "{pipeline}");
        }
        for listed in [
            rawdoc! { "name": "a", "type": "view" },
            rawdoc! { "name": "a", "type": "view", "options": { "pipeline": [] } },
            rawdoc! { "name": "a" },
            rawdoc! { "name": "a", "type": "new", "options": {} },
        ] {
            assert_eq!(read_by(&listed), None);
        }
    }
}
