use datawicket_core::catalog::{ObjectKind, ObjectRef};
use tokio_postgres::{Row, types::Type};

use super::{
    error::CatalogError,
    read::{Query, ReadOnly},
};

/// What Postgres calls a relation.
#[derive(Clone, Copy)]
pub(super) enum RelationKind {
    Table,
    ForeignTable,
    View,
    MaterializedView,
}

impl RelationKind {
    /// Reads `pg_class.relkind`. The queries only ask for these.
    pub(super) fn of(relkind: &str) -> Self {
        match relkind {
            "v" => Self::View,
            "m" => Self::MaterializedView,
            "f" => Self::ForeignTable,
            _ => Self::Table,
        }
    }

    pub(super) fn object(self) -> ObjectKind {
        match self {
            Self::Table | Self::ForeignTable => ObjectKind::Table,
            Self::View => ObjectKind::View,
            Self::MaterializedView => ObjectKind::MaterializedView,
        }
    }
}

pub(super) struct Relation {
    pub oid: u32,
    pub kind: RelationKind,
}

/// Database, schema and name.
pub(super) fn names(object: &ObjectRef) -> Result<[&str; 3], CatalogError> {
    match object.path.as_slice() {
        [database, schema, name] => Ok([database, schema, name]),
        _ => Err(CatalogError::Missing),
    }
}

impl ReadOnly<'_> {
    /// Leaves out what is not there.
    pub(super) async fn find_relations(
        &mut self,
        objects: &[ObjectRef],
    ) -> Result<Vec<Relation>, CatalogError> {
        let names = objects.iter().map(names).collect::<Result<Vec<_>, _>>()?;
        let [databases, schemas, relations] =
            [0, 1, 2].map(|part| names.iter().map(|names| names[part]).collect::<Vec<_>>());
        let rows = self
            .rows(Query {
                sql: include_str!("sql/find_relations.sql"),
                parameters: &[
                    (&databases, Type::TEXT_ARRAY),
                    (&schemas, Type::TEXT_ARRAY),
                    (&relations, Type::TEXT_ARRAY),
                ],
            })
            .await?;
        rows.iter().map(relation).collect()
    }

    /// A view that took the place of a table is another object.
    pub(super) async fn find_relation(
        &mut self,
        object: &ObjectRef,
    ) -> Result<Relation, CatalogError> {
        self.find_relations(std::slice::from_ref(object))
            .await?
            .pop()
            .filter(|found| found.kind.object() == object.kind)
            .ok_or(CatalogError::Missing)
    }

    /// For what has no more than one match. `sql` takes the three names.
    pub(super) async fn find(
        &mut self,
        sql: &'static str,
        object: &ObjectRef,
    ) -> Result<Row, CatalogError> {
        let [database, schema, name] = names(object)?;
        self.rows(Query {
            sql,
            parameters: &[
                (&database, Type::TEXT),
                (&schema, Type::TEXT),
                (&name, Type::TEXT),
            ],
        })
        .await?
        .pop()
        .ok_or(CatalogError::Missing)
    }
}

fn relation(row: &Row) -> Result<Relation, CatalogError> {
    Ok(Relation {
        oid: row.try_get(0)?,
        kind: RelationKind::of(row.try_get(1)?),
    })
}
