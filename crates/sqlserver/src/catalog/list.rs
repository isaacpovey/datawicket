use datawicket_core::catalog::{CatalogObject, ObjectKind, ObjectRef};

use super::{
    completion::functions,
    error::CatalogError,
    object::{about, object},
};
use crate::connection::{Client, Query, Row};

pub(crate) async fn list(client: &mut Client) -> Result<Vec<CatalogObject>, CatalogError> {
    let schemas = client
        .rows(Query::of(include_str!("sql/schemas.sql")))
        .await?;
    let schemas = schemas.iter().map(|row| {
        Ok(without_storage(ObjectRef {
            kind: ObjectKind::Schema,
            path: vec![row.text(0)?, row.text(1)?],
        }))
    });
    let relations = relations(client, None).await?;
    let functions = functions(client).await?.into_iter();
    let functions = functions.map(|function| Ok(without_storage(function.object)));
    schemas
        .chain(relations.into_iter().map(Ok))
        .chain(functions)
        .collect()
}

pub(super) async fn relations(
    client: &mut Client,
    ids: Option<&[i64]>,
) -> Result<Vec<CatalogObject>, CatalogError> {
    let query = about(include_str!("sql/relations.sql"), ids);
    client.rows(query).await?.iter().map(relation).collect()
}

fn relation(row: &Row) -> Result<CatalogObject, CatalogError> {
    let size = |place| -> Result<Option<u64>, CatalogError> {
        let size = row.optional_integer(place)?;
        Ok(size.and_then(|size| size.try_into().ok()))
    };
    Ok(CatalogObject {
        object: object(row)?,
        estimated_rows: size(4)?,
        size_bytes: size(5)?,
    })
}

fn without_storage(object: ObjectRef) -> CatalogObject {
    CatalogObject {
        object,
        estimated_rows: None,
        size_bytes: None,
    }
}
