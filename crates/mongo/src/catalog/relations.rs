use std::{collections::HashMap, time::Duration};

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef, Relation, RelationSource},
    value::Value,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use mongodb::bson::{Bson, doc, oid::ObjectId};

use super::{
    error::{CatalogError, if_available},
    list::{AT_ONCE, collections},
    namespace::{CollectionKind, Namespace},
    read::{Command, Reader},
    sample::Sampled,
};

/// For all guesses about one collection.
const TIME_LIMIT: Duration = Duration::from_secs(3);
const MAX_GUESSES: usize = 20;
const NULL: &str = "null";

/// A field that is named like another collection.
struct Guess {
    field: String,
    ids: Vec<Bson>,
    target: Namespace,
}

/// Fields that hold the ids of documents in the collection they are named after. MongoDB does
/// not declare relations.
pub(super) async fn guesses(
    reader: Reader<'_>,
    object: &ObjectRef,
    fields: &[Sampled],
) -> Result<Vec<Relation>, CatalogError> {
    let database = Namespace::of(object)?.database;
    let reader = reader.within(TIME_LIMIT);
    let fields: Vec<_> = fields.iter().filter_map(ids_in).collect();
    if fields.is_empty() {
        return Ok(vec![]);
    }
    let listed = if_available(collections(reader, &database).await)?;
    let by_name: HashMap<_, _> = listed
        .unwrap_or_default()
        .into_iter()
        .filter(|listed| listed.kind == CollectionKind::Collection)
        .map(|listed| (plain(&listed.namespace.collection), listed.namespace))
        .collect();
    let guesses = fields.into_iter().filter_map(|(field, ids)| {
        let name = field.rsplit('.').next()?;
        let target = names_after(name)
            .find_map(|name| by_name.get(&name))?
            .clone();
        Some(Guess { field, ids, target })
    });
    let checked = stream::iter(guesses.take(MAX_GUESSES))
        .map(|guess| async move {
            let holds = if_available(has_most_ids(reader, &guess).await)?;
            Ok::<_, CatalogError>((holds == Some(true)).then_some(guess))
        })
        .buffered(AT_ONCE)
        .try_collect::<Vec<_>>()
        .await?;
    let relation = |guess| relation(guess, object);
    Ok(checked.into_iter().flatten().map(relation).collect())
}

/// The field as a filter names it, if it holds nothing but object ids.
fn ids_in(sampled: &Sampled) -> Option<(String, Vec<Bson>)> {
    let field = &sampled.field;
    let is_id = |name: &str| name == "objectId" || name == NULL;
    let can_be_named = |name: &String| !name.contains('.');
    let is_reference = !field.in_primary_key
        && field.types.iter().all(|shared| is_id(&shared.name))
        && field.path.iter().all(can_be_named);
    let ids: Vec<_> = sampled
        .values
        .iter()
        .filter_map(|value| {
            let Value::ObjectId(id) = value else {
                return None;
            };
            Some(Bson::ObjectId(ObjectId::from_bytes(*id)))
        })
        .collect();
    (is_reference && !ids.is_empty()).then(|| (field.path.join("."), ids))
}

/// `user_profiles` and `userProfiles` are the same name.
fn plain(name: &str) -> String {
    name.to_lowercase().replace(['_', '-'], "")
}

/// What the collection that a field points to may be called: `userId` is in `user` or `users`.
fn names_after(field: &str) -> impl Iterator<Item = String> {
    let field = plain(field);
    let one = field.strip_suffix("id").unwrap_or(&field).to_owned();
    let several = one.strip_suffix('y').map(|stem| format!("{stem}ies"));
    let ended = ["s", "es"].map(|ending| format!("{one}{ending}"));
    [one].into_iter().chain(ended).chain(several)
}

/// Whether at least eight of ten ids are there.
async fn has_most_ids(reader: Reader<'_>, guess: &Guess) -> Result<bool, CatalogError> {
    let document = doc! {
        "find": &guess.target.collection,
        "filter": { "_id": { "$in": &guess.ids } },
        "projection": { "_id": 1 },
    };
    let database = &guess.target.database;
    let found = reader.all(Command { database, document }).await?;
    Ok(found.len() * 10 >= guess.ids.len() * 8)
}

fn relation(guess: Guess, object: &ObjectRef) -> Relation {
    Relation {
        name: guess.field.clone(),
        source: RelationSource::Guessed,
        from: object.clone(),
        from_fields: vec![guess.field],
        to: guess.target.object(ObjectKind::Collection),
        to_fields: vec!["_id".to_owned()],
    }
}
