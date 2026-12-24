mod cache;
mod example;
mod range;
mod seen;
mod tally;
#[cfg(test)]
mod tests;
mod values;

use std::{ops::ControlFlow, sync::Arc, time::Duration};

use datawicket_core::catalog::Relation;
use mongodb::{bson::doc, error::ErrorKind};
use tokio::time::Instant;

pub(super) use cache::{Age, Sample, Samples, Wanted};
pub use values::EXAMPLES;
pub(super) use values::Sampled;
pub(crate) use values::type_name;

use super::{
    Catalog,
    error::CatalogError,
    namespace::Namespace,
    read::{Command, Reader},
    relations::guesses,
    view::{JavaScript, javascript},
};
use tally::Tally;

const DOCUMENTS: u32 = 1000;
const RANDOM_LIMIT: Duration = Duration::from_secs(5);
/// Leaves time for the rest of the call.
const FIRST_LIMIT: Duration = Duration::from_secs(15);
/// Documents can be 16 MB each. Fewer of them make a sample too.
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// About what a relation takes besides the name of its field, which it holds twice.
const RELATION_BYTES: usize = 1024;

impl Catalog {
    pub(super) async fn sample(
        &self,
        reader: Reader<'_>,
        wanted: Wanted<'_>,
    ) -> Result<Arc<Sample>, CatalogError> {
        let Wanted {
            namespace, kind, ..
        } = wanted;
        let take = async {
            let kind = match kind {
                Some(kind) => kind,
                None => namespace.kind(reader).await?,
            };
            match javascript(reader, namespace, kind).await? {
                JavaScript::Possible => return Ok(Sample::withheld()),
                JavaScript::Absent => {}
            }
            let tally = tally(reader, namespace).await?;
            let (documents, bytes) = (tally.count(), tally.bytes());
            let sampled = tally.into_fields();
            let object = namespace.object(kind.object());
            let relations = guesses(reader, &object, &sampled).await?;
            Ok(Sample {
                documents: Some(documents),
                bytes: bytes + relations.iter().map(estimate).sum::<usize>(),
                relations,
                fields: sampled.into_iter().map(|sampled| sampled.field).collect(),
                taken_at: Instant::now(),
            })
        };
        self.samples.get(wanted, take).await
    }
}

fn estimate(relation: &Relation) -> usize {
    RELATION_BYTES + 2 * relation.name.len()
}

/// Random documents, or the first ones where the server refuses that or takes too long.
async fn tally(reader: Reader<'_>, namespace: &Namespace) -> Result<Tally, CatalogError> {
    let (random, outcome) = read(reader.within(RANDOM_LIMIT), random_documents(namespace)).await;
    match outcome {
        Ok(()) => return Ok(random),
        Err(CatalogError::TimedOut) => {}
        Err(CatalogError::Server(error)) if matches!(*error.kind, ErrorKind::Command(_)) => {}
        Err(error) => return Err(error),
    }
    let (first, outcome) = read(reader.within(FIRST_LIMIT), first_documents(namespace)).await;
    match outcome {
        Err(CatalogError::TimedOut) if first.count() > 0 => Ok(first),
        outcome => outcome.map(|()| first),
    }
}

fn random_documents(namespace: &Namespace) -> Command<'_> {
    let document = doc! {
        "aggregate": &namespace.collection,
        "pipeline": [{ "$sample": { "size": DOCUMENTS } }],
        "cursor": { "batchSize": DOCUMENTS },
    };
    let database = &namespace.database;
    Command { database, document }
}

fn first_documents(namespace: &Namespace) -> Command<'_> {
    let document = doc! {
        "find": &namespace.collection,
        "limit": DOCUMENTS,
        "batchSize": DOCUMENTS,
    };
    let database = &namespace.database;
    Command { database, document }
}

/// Also what was read before it failed.
async fn read(reader: Reader<'_>, command: Command<'_>) -> (Tally, Result<(), CatalogError>) {
    let mut tally = Tally::default();
    let mut bytes = 0;
    let outcome = reader
        .each(command, |document| {
            tally.add(document);
            bytes += document.as_bytes().len();
            // A server can send more than it was asked for
            match bytes < MAX_BYTES && tally.count() < DOCUMENTS {
                true => ControlFlow::Continue(()),
                false => ControlFlow::Break(()),
            }
        })
        .await;
    (tally, outcome)
}
