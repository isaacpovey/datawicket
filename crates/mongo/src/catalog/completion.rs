use datawicket_core::catalog::{CompletionData, CompletionObject, ObjectRef};
use futures_util::{StreamExt, TryStreamExt, stream};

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
        let samples: Vec<_> = objects
            .iter()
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

    /// Without fields when this user may not read it.
    async fn sampled(
        &self,
        reader: Reader<'_>,
        object: &ObjectRef,
    ) -> Result<CompletionData, CatalogError> {
        let namespace = Namespace::of(object)?;
        let wanted = Wanted {
            namespace: &namespace,
            kind: object.kind,
            age: Age::Recent,
        };
        let sample = if_available(self.sample(reader, wanted).await)?;
        let (fields, relations) = sample.map_or_else(Default::default, |sample| {
            (sample.fields.clone(), sample.relations.clone())
        });
        Ok(CompletionData {
            objects: vec![CompletionObject {
                object: object.clone(),
                fields,
            }],
            relations,
            functions: vec![],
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
    });
    Ok(CompletionData {
        objects: objects.collect(),
        ..CompletionData::default()
    })
}
