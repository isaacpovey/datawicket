use datawicket_core::catalog::{
    Constraint, Field, Index, ObjectDetail, ObjectKind, ObjectRef, Relation, RelationSource,
    TypeShare,
};
use tokio_postgres::{Row, types::Type};

use super::{
    error::CatalogError,
    object::RelationKind,
    read::{Parameter, Query, ReadOnly, SearchPath},
};
use crate::connection::Connection;

pub(super) const COLUMNS: &str = include_str!("sql/columns.sql");
pub(super) const FOREIGN_KEYS: &str = include_str!("sql/foreign_keys.sql");

pub(crate) async fn describe(
    connection: &mut Connection,
    object: &ObjectRef,
) -> Result<ObjectDetail, CatalogError> {
    must_have_columns(object.kind)?;
    let mut read = ReadOnly::begin(connection, SearchPath::CatalogFirst).await?;
    let oid = read.find_relation(object).await?.oid;
    let answers = &read.answers;
    let several = vec![oid];
    let relation: [Parameter<'_>; 1] = [(&oid, Type::OID)];
    let relations: [Parameter<'_>; 1] = [(&several, Type::OID_ARRAY)];
    let with_defaults: [Parameter<'_>; 2] = [(&several, Type::OID_ARRAY), (&true, Type::BOOL)];
    let read_with = |sql, parameters| answers.rows(Query { sql, parameters });
    let answered = async {
        tokio::try_join!(
            read_with(COLUMNS, &with_defaults),
            read_with(include_str!("sql/indexes.sql"), &relation),
            read_with(FOREIGN_KEYS, &relations),
            read_with(include_str!("sql/constraints.sql"), &relation),
            read_with(include_str!("sql/comment.sql"), &relation),
        )
    };
    let (columns, indexes, foreign_keys, constraints, comment) = read.server.wait(answered).await?;
    Ok(ObjectDetail {
        object: object.clone(),
        comment: comment
            .first()
            .map(|row| row.try_get(0))
            .transpose()?
            .flatten(),
        fields: columns
            .iter()
            .filter_map(|row| field(row).transpose())
            .collect::<Result<_, _>>()?,
        indexes: indexes.iter().map(index).collect::<Result<_, _>>()?,
        relations: foreign_keys
            .iter()
            .map(foreign_key)
            .collect::<Result<_, _>>()?,
        constraints: constraints
            .iter()
            .map(constraint)
            .collect::<Result<_, _>>()?,
        sampled_documents: None,
    })
}

fn must_have_columns(kind: ObjectKind) -> Result<(), CatalogError> {
    match kind {
        ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => Ok(()),
        ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::Function
        | ObjectKind::Type
        | ObjectKind::Collection => Err(CatalogError::NotDescribed),
    }
}

/// The table or view that a row of `columns.sql` is about.
pub(super) fn owner(row: &Row) -> Result<ObjectRef, CatalogError> {
    Ok(ObjectRef {
        kind: RelationKind::of(row.try_get(3)?).object(),
        path: vec![row.try_get(0)?, row.try_get(1)?, row.try_get(2)?],
    })
}

/// `None` for a table without columns.
pub(super) fn field(row: &Row) -> Result<Option<Field>, CatalogError> {
    let Some(name) = row.try_get(4)? else {
        return Ok(None);
    };
    Ok(Some(Field {
        path: vec![name],
        types: vec![TypeShare {
            name: row.try_get(5)?,
            share: 1.0,
        }],
        nullable: row.try_get(6)?,
        default: row.try_get(7)?,
        in_primary_key: row.try_get(8)?,
        presence: 1.0,
        examples: vec![],
        range: None,
        allowed_values: row.try_get(9)?,
        comment: row.try_get(10)?,
    }))
}

fn index(row: &Row) -> Result<Index, CatalogError> {
    let size: Option<i64> = row.try_get(3)?;
    let scans: Option<i64> = row.try_get(4)?;
    Ok(Index {
        name: row.try_get(0)?,
        definition: row.try_get(1)?,
        unique: row.try_get(2)?,
        size_bytes: size.and_then(|size| size.try_into().ok()),
        scans: scans.and_then(|scans| scans.try_into().ok()),
    })
}

/// Only tables have foreign keys.
pub(super) fn foreign_key(row: &Row) -> Result<Relation, CatalogError> {
    let table = |schema, name| -> Result<_, CatalogError> {
        Ok(ObjectRef {
            kind: ObjectKind::Table,
            path: vec![row.try_get(0)?, row.try_get(schema)?, row.try_get(name)?],
        })
    };
    Ok(Relation {
        name: row.try_get(1)?,
        source: RelationSource::Declared,
        from: table(2, 3)?,
        from_fields: row.try_get(4)?,
        to: table(5, 6)?,
        to_fields: row.try_get(7)?,
    })
}

fn constraint(row: &Row) -> Result<Constraint, CatalogError> {
    Ok(Constraint {
        name: row.try_get(0)?,
        definition: row.try_get(1)?,
    })
}
