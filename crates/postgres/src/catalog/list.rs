use datawicket_core::catalog::{CatalogObject, ObjectKind, ObjectRef};
use tokio_postgres::{Row, types::Type};

use super::{
    error::CatalogError,
    object::RelationKind,
    read::{Query, ReadOnly, SearchPath},
};
use crate::connection::Connection;

pub(super) const RELATIONS: &str = include_str!("sql/relations.sql");
pub(super) const FUNCTIONS: &str = include_str!("sql/functions.sql");

pub(crate) async fn list(connection: &mut Connection) -> Result<Vec<CatalogObject>, CatalogError> {
    let mut read = ReadOnly::begin(connection, SearchPath::CatalogFirst).await?;
    let answers = &read.answers;
    let all = |sql| {
        answers.rows(Query {
            sql,
            parameters: &[],
        })
    };
    let every_relation = Query {
        sql: RELATIONS,
        parameters: &[(&None::<u32>, Type::OID)],
    };
    let any = None::<&str>;
    let every_function = Query {
        sql: FUNCTIONS,
        parameters: &[(&any, Type::TEXT), (&any, Type::TEXT), (&any, Type::TEXT)],
    };
    let answered = async {
        tokio::try_join!(
            all(include_str!("sql/schemas.sql")),
            answers.rows(every_relation),
            answers.rows(every_function),
            all(include_str!("sql/enum_types.sql")),
        )
    };
    let (schemas, relations, functions, types) = read.server.wait(answered).await?;
    let schemas = schemas.iter().map(schema);
    let relations = relations.iter().map(relation);
    let functions = functions.iter().map(|row| named(ObjectKind::Function, row));
    let types = types.iter().map(|row| named(ObjectKind::Type, row));
    schemas
        .chain(relations)
        .chain(functions)
        .chain(types)
        .collect()
}

fn schema(row: &Row) -> Result<CatalogObject, CatalogError> {
    Ok(without_storage(ObjectRef {
        kind: ObjectKind::Schema,
        path: vec![row.try_get(0)?, row.try_get(1)?],
    }))
}

pub(super) fn relation(row: &Row) -> Result<CatalogObject, CatalogError> {
    let rows: Option<i64> = row.try_get(4)?;
    let bytes: Option<i64> = row.try_get(5)?;
    Ok(CatalogObject {
        object: ObjectRef {
            kind: RelationKind::of(row.try_get(3)?).object(),
            path: vec![row.try_get(0)?, row.try_get(1)?, row.try_get(2)?],
        },
        estimated_rows: rows.and_then(|rows| rows.try_into().ok()),
        size_bytes: bytes.and_then(|bytes| bytes.try_into().ok()),
    })
}

pub(super) fn named(kind: ObjectKind, row: &Row) -> Result<CatalogObject, CatalogError> {
    Ok(without_storage(ObjectRef {
        kind,
        path: vec![row.try_get(0)?, row.try_get(1)?, row.try_get(2)?],
    }))
}

fn without_storage(object: ObjectRef) -> CatalogObject {
    CatalogObject {
        object,
        estimated_rows: None,
        size_bytes: None,
    }
}
