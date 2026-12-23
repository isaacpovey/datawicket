use datawicket_core::catalog::{ObjectKind, ObjectRef};
use futures_util::future::try_join_all;
use tokio_postgres::types::Type;

use super::{
    error::CatalogError,
    list::FUNCTIONS,
    object::RelationKind,
    read::{Answers, Parameter, Query, ReadOnly, SearchPath},
};
use crate::{connection::Connection, error::PostgresError};

/// `pg_proc.prokind` of a function that Postgres cannot write the source of.
const AGGREGATE: &str = "a";

struct Target {
    /// The catalog that lists it.
    class: &'static str,
    oid: u32,
    /// Queries that give the statements to create it, in the order they must run.
    statements: &'static [&'static str],
}

pub(crate) async fn definition(
    connection: &mut Connection,
    object: &ObjectRef,
) -> Result<Option<String>, CatalogError> {
    let mut read = ReadOnly::begin(connection, SearchPath::CatalogFirst).await?;
    let Some(target) = read.find_target(object).await? else {
        return Ok(None);
    };
    read.search(SearchPath::CatalogOnly).await?;
    let ReadOnly { answers, server } = &mut read;
    let object: [Parameter<'_>; 1] = [(&target.oid, Type::OID)];
    let whole: [Parameter<'_>; 2] = [(&target.class, Type::TEXT), (&target.oid, Type::OID)];
    let texts = |sql, parameters| answers.texts(Query { sql, parameters });
    let answered = async {
        tokio::try_join!(
            try_join_all(target.statements.iter().map(|sql| texts(sql, &object))),
            texts(include_str!("sql/definition/comments.sql"), &whole),
            texts(include_str!("sql/definition/left_out.sql"), &whole),
            texts(include_str!("sql/definition/needs.sql"), &whole),
        )
    };
    let (statements, comments, left_out, needs) = server.wait(answered).await?;
    let notes = [note("Does not include", &left_out), note("Needs", &needs)];
    let source = statements
        .iter()
        .flatten()
        .chain(&comments)
        .map(|statement| format!("{};\n", statement.trim_end()));
    Ok(Some(notes.into_iter().flatten().chain(source).collect()))
}

/// Names in here may hold line breaks, and what follows one would no longer be a comment.
fn note(label: &str, names: &[String]) -> Option<String> {
    let names = names.join(", ").replace(['\n', '\r'], " ");
    (!names.is_empty()).then(|| format!("-- {label}: {names}\n"))
}

impl ReadOnly<'_> {
    async fn find_target(&mut self, object: &ObjectRef) -> Result<Option<Target>, CatalogError> {
        match object.kind {
            ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView => {
                let relation = self.find_relation(object).await?;
                Ok(relation_statements(relation.kind).map(|statements| Target {
                    class: "pg_catalog.pg_class",
                    oid: relation.oid,
                    statements,
                }))
            }
            ObjectKind::Function => {
                let function = self.find(FUNCTIONS, object).await?;
                let kind: &str = function.try_get(4)?;
                Ok((kind != AGGREGATE).then_some(Target {
                    class: "pg_catalog.pg_proc",
                    oid: function.try_get(3)?,
                    statements: &["select pg_catalog.pg_get_functiondef($1)"],
                }))
            }
            ObjectKind::Type => Ok(Some(Target {
                class: "pg_catalog.pg_type",
                oid: self
                    .find(include_str!("sql/find_type.sql"), object)
                    .await?
                    .try_get(0)?,
                statements: &[include_str!("sql/definition/enum_type.sql")],
            })),
            ObjectKind::Database | ObjectKind::Schema | ObjectKind::Collection => Ok(None),
        }
    }
}

impl Answers<'_> {
    async fn texts(&self, query: Query<'_>) -> Result<Vec<String>, PostgresError> {
        let rows = self.rows(query).await?;
        rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
    }
}

fn relation_statements(kind: RelationKind) -> Option<&'static [&'static str]> {
    match kind {
        RelationKind::Table => Some(&[
            include_str!("sql/definition/sequences.sql"),
            include_str!("sql/definition/table.sql"),
            include_str!("sql/definition/alterations.sql"),
        ]),
        RelationKind::View => Some(&[include_str!("sql/definition/view.sql")]),
        RelationKind::MaterializedView => Some(&[
            include_str!("sql/definition/view.sql"),
            include_str!("sql/definition/alterations.sql"),
        ]),
        RelationKind::ForeignTable => None,
    }
}
