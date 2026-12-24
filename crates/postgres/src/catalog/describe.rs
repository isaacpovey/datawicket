use datawicket_core::catalog::{
    Constraint, Enforces, Field, Index, IndexKey, ObjectDetail, ObjectKind, ObjectRef, PathKind,
    Relation, RelationSource, Scans, TypeShare,
};
use time::OffsetDateTime;
use tokio_postgres::{Row, types::Type};

use super::{
    error::CatalogError,
    list::{self, RELATIONS},
    object::RelationKind,
    read::{Parameter, Query, ReadOnly, SearchPath},
};
use crate::connection::Connection;

pub(super) const COLUMNS: &str = include_str!("sql/columns.sql");
pub(super) const FOREIGN_KEYS: &str = include_str!("sql/foreign_keys.sql");
/// Nearly every index has it, so that it says nothing.
const USUAL_METHOD: &str = "btree ";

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
            read_with(RELATIONS, &relation),
            read_with(COLUMNS, &with_defaults),
            read_with(include_str!("sql/indexes.sql"), &relation),
            read_with(FOREIGN_KEYS, &relations),
            read_with(include_str!("sql/constraints.sql"), &relation),
            read_with(include_str!("sql/comment.sql"), &relation),
        )
    };
    let (listed, columns, indexes, foreign_keys, constraints, comment) =
        read.server.wait(answered).await?;
    // Not listed when it is one part of a partitioned table.
    let listed = listed.first().map(list::relation).transpose()?;
    Ok(ObjectDetail {
        object: object.clone(),
        estimated_rows: listed.as_ref().and_then(|listed| listed.estimated_rows),
        size_bytes: listed.as_ref().and_then(|listed| listed.size_bytes),
        comment: comment
            .first()
            .map(|row| row.try_get(0))
            .transpose()?
            .flatten(),
        fields: columns
            .iter()
            .filter_map(|row| field(row).transpose())
            .collect::<Result<_, _>>()?,
        indexes: Some(indexes.iter().map(index).collect::<Result<_, _>>()?),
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
        path_kind: PathKind::OneField,
        mixed: None,
        examples: vec![],
        range: None,
        allowed_values: row.try_get(9)?,
        comment: row.try_get(10)?,
    }))
}

fn index(row: &Row) -> Result<Index, CatalogError> {
    let summary: &str = row.try_get(2)?;
    let size: Option<i64> = row.try_get(5)?;
    let scans: Option<i64> = row.try_get(6)?;
    let since: Option<i64> = row.try_get(7)?;
    let since = since.and_then(|since| OffsetDateTime::from_unix_timestamp(since).ok());
    let counted = |count| Scans { count, since };
    let columns: Vec<Option<String>> = row.try_get(3)?;
    let key = |column: Option<String>| column.map_or(IndexKey::Expression, IndexKey::Field);
    Ok(Index {
        name: row.try_get(0)?,
        definition: row.try_get(1)?,
        summary: summary
            .strip_prefix(USUAL_METHOD)
            .unwrap_or(summary)
            .to_owned(),
        keys: columns.into_iter().map(key).collect(),
        enforces: match (row.try_get(4)?, row.try_get(8)?) {
            (true, _) => Some(Enforces::UniqueValues),
            (false, true) => Some(Enforces::Exclusion),
            (false, false) => None,
        },
        usable: row.try_get(9)?,
        partial: row.try_get(10)?,
        size_bytes: size.and_then(|size| size.try_into().ok()),
        scans: scans.and_then(|scans| scans.try_into().ok()).map(counted),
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
