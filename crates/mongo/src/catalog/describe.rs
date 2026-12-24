use datawicket_core::catalog::{Constraint, ObjectDetail, ObjectRef};
use futures_util::future::try_join3;
use mongodb::bson::{RawDocument, RawDocumentBuf};

use super::{
    Catalog,
    error::{CatalogError, if_available},
    indexes::{Indexed, indexes},
    namespace::{CollectionKind, Namespace},
    read::Reader,
    sample::{Age, Wanted},
};
use crate::value::shown;

const VALIDATOR: &str = "validator";
const VALIDATION: [&str; 3] = [VALIDATOR, "validationLevel", "validationAction"];

impl Catalog {
    /// Always from a new sample, so asking twice is how to sample again.
    pub(crate) async fn describe(
        &self,
        reader: Reader<'_>,
        object: &ObjectRef,
    ) -> Result<ObjectDetail, CatalogError> {
        let namespace = Namespace::of(object)?;
        let kind = namespace.kind(reader).await?;
        let in_shell = &namespace.in_shell(&self.default_database);
        let indexes = async {
            match kind {
                CollectionKind::View => Ok(vec![]),
                CollectionKind::Collection | CollectionKind::TimeSeries => {
                    let namespace = &namespace;
                    let of = Indexed {
                        namespace,
                        in_shell,
                    };
                    indexes(reader, of).await
                }
            }
        };
        let wanted = Wanted {
            namespace: &namespace,
            kind: Some(kind),
            age: Age::New,
        };
        let (sample, constraints, indexes) = try_join3(
            self.sample(reader, wanted),
            constraints(reader, &namespace),
            indexes,
        )
        .await?;
        Ok(ObjectDetail {
            object: namespace.object(kind.object()),
            comment: None,
            fields: sample.fields.clone(),
            indexes,
            relations: sample.relations.clone(),
            constraints,
            sampled_documents: sample.documents.map(u64::from),
        })
    }
}

async fn constraints(
    reader: Reader<'_>,
    namespace: &Namespace,
) -> Result<Vec<Constraint>, CatalogError> {
    let listed = if_available(namespace.options(reader).await)?;
    let options = listed.as_ref().map(|listed| listed.get_document("options"));
    match options {
        Some(Ok(options)) => validator(options).map(Vec::from_iter),
        Some(Err(_)) | None => Ok(vec![]),
    }
}

fn validator(options: &RawDocument) -> Result<Option<Constraint>, CatalogError> {
    let mut validation = RawDocumentBuf::new();
    for option in options {
        let (name, value) = option.or(Err(CatalogError::Malformed))?;
        if VALIDATION.contains(&name.as_str()) {
            validation.append(name, value);
        }
    }
    match options.get_document(VALIDATOR) {
        Ok(rules) if !rules.is_empty() => Ok(Some(Constraint {
            name: VALIDATOR.to_owned(),
            definition: shown(&validation)?,
        })),
        Ok(_) | Err(_) => Ok(None),
    }
}
