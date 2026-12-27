use datawicket_core::catalog::{CompletionData, CompletionObject, ObjectRef};
use futures_util::{StreamExt, TryStreamExt, stream};
use indexmap::IndexSet;

use super::{
    Catalog,
    error::{CatalogError, if_available},
    list::{AT_ONCE, collections_of, databases},
    namespace::Namespace,
    read::Reader,
    sample::{Age, Wanted},
};

impl Catalog {
    pub(crate) async fn completion_data(
        &self,
        reader: Reader<'_>,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, CatalogError> {
        let Some(objects) = objects else {
            return names(reader).await;
        };
        let samples: Vec<_> = IndexSet::<_>::from_iter(objects)
            .into_iter()
            .map(|object| self.sampled(reader, object))
            .collect();
        let sampled = stream::iter(samples)
            .buffered(AT_ONCE)
            .try_collect::<Vec<_>>()
            .await?;
        Ok(sampled
            .into_iter()
            .fold(CompletionData::default(), |mut all, one| {
                all.objects.extend(one.objects);
                all.relations.extend(one.relations);
                all
            }))
    }

    /// Without fields when it is gone or this user may not read it.
    async fn sampled(
        &self,
        reader: Reader<'_>,
        object: &ObjectRef,
    ) -> Result<CompletionData, CatalogError> {
        let namespace = Namespace::of(object)?;
        let wanted = Wanted {
            namespace: &namespace,
            kind: None,
            age: Age::Recent,
        };
        let sample = match self.sample(reader, wanted).await {
            Err(CatalogError::Missing) => None,
            sample => if_available(sample)?,
        };
        reader.keep(sample.as_ref().map_or(0, |sample| sample.bytes))?;
        let documents = sample.as_ref().and_then(|sample| sample.documents);
        let (fields, relations) = sample.map_or_else(Default::default, |sample| {
            (sample.fields.clone(), sample.relations.clone())
        });
        Ok(CompletionData {
            objects: vec![CompletionObject {
                object: object.clone(),
                fields,
                sampled_documents: documents.map(u64::from),
            }],
            relations,
            ..CompletionData::default()
        })
    }
}

/// Without fields, which would take a sample of every collection.
async fn names(reader: Reader<'_>) -> Result<CompletionData, CatalogError> {
    let databases = databases(reader).await?;
    let collections = collections_of(reader, &databases).await?;
    let objects = collections.into_iter().map(|listed| CompletionObject {
        object: listed.namespace.object(listed.kind.object()),
        fields: vec![],
        sampled_documents: None,
    });
    Ok(CompletionData {
        objects: objects.collect(),
        ..CompletionData::default()
    })
}

#[cfg(test)]
mod tests {
    use datawicket_core::catalog::ObjectKind;
    use mongodb::{Client, options::ClientOptions};
    use tokio::time::Instant;

    use super::*;
    use crate::catalog::{Call, sample::Sample};

    async fn catalog(sampled: &[&str], bytes: usize) -> Catalog {
        let catalog = Catalog::of("activity".to_owned());
        for collection in sampled {
            let namespace = &Namespace::of(&object(collection)).unwrap();
            let sample = Sample {
                documents: Some(1),
                fields: vec![],
                relations: vec![],
                bytes,
                taken_at: Instant::now(),
            };
            let wanted = Wanted {
                namespace,
                kind: None,
                age: Age::New,
            };
            catalog
                .samples
                .get(wanted, async { Ok(sample) })
                .await
                .unwrap();
        }
        catalog
    }

    fn object(collection: &str) -> ObjectRef {
        ObjectRef {
            kind: ObjectKind::Collection,
            path: vec!["activity".to_owned(), collection.to_owned()],
        }
    }

    /// Never sends anything, as every sample is already there.
    fn call() -> Call {
        Call::on((
            Client::with_options(ClientOptions::default()).unwrap(),
            None,
        ))
    }

    #[tokio::test]
    async fn a_collection_that_is_asked_for_twice_is_there_once() {
        let catalog = catalog(&["carts", "users"], 1).await;
        let asked = ["users", "carts", "users", "users"].map(object);
        let answer = catalog.completion_data(call().reader(), Some(&asked)).await;
        let objects: Vec<_> = answer.unwrap().objects;
        let objects: Vec<_> = objects.into_iter().map(|it| it.object).collect();
        assert_eq!(objects, ["users", "carts"].map(object));
    }

    #[tokio::test]
    async fn samples_that_are_already_there_count_too() {
        let third = 22 * 1024 * 1024;
        let catalog = catalog(&["carts", "users"], third).await;
        let asked = ["carts", "users"].map(object);
        let answer = catalog.completion_data(call().reader(), Some(&asked)).await;
        assert!(answer.is_ok());

        // Two calls that share what they may keep
        let call = call();
        let first = catalog.completion_data(call.reader(), Some(&asked)).await;
        let second = catalog.completion_data(call.reader(), Some(&asked)).await;
        assert!(first.is_ok());
        assert!(matches!(second, Err(CatalogError::AnswerTooLarge)));
    }
}
