use tokio_postgres::{
    Client, Row,
    types::{Oid, ToSql, Type},
};

const RELATION: &str = include_str!("relation.sql");
const UNIQUE_KEYS: &str = include_str!("unique_keys.sql");

/// What the server says about a relation with columns.
pub(crate) struct Table {
    /// Stays the same when its schema gets another name.
    pub oid: Oid,
    pub database: String,
    pub columns: Vec<TableColumn>,
    pub unique_keys: Vec<UniqueKey>,
    pub kind: TableKind,
    /// A rule can turn a change to this table into anything else.
    pub has_rules: bool,
    pub row_security: RowSecurity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableKind {
    /// Also one that is split into partitions.
    Alone,
    /// Others inherit from it. Its keys say nothing about their rows, which it has too.
    Parent,
    /// Such as a view or a foreign table.
    NotATable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowSecurity {
    /// Policies decide which rows a role can see and change.
    Enabled,
    Disabled,
}

pub(crate) struct TableColumn {
    pub name: String,
    /// For a cast that rounds a value the way the column does.
    pub type_name: String,
    /// For a cast that leaves the value alone.
    pub base_type_name: String,
}

pub(crate) struct UniqueKey {
    pub columns: Vec<String>,
    pub is_primary: bool,
}

pub(crate) struct TableName<'a> {
    pub schema: Option<&'a str>,
    pub name: &'a str,
}

impl RowSecurity {
    pub(crate) fn from_row(relation: &Row) -> Result<Self, tokio_postgres::Error> {
        Ok(match relation.try_get("has_row_security")? {
            true => Self::Enabled,
            false => Self::Disabled,
        })
    }
}

impl Table {
    /// `None` when there is no such relation.
    pub(crate) async fn look_up(
        client: &Client,
        name: &TableName<'_>,
    ) -> Result<Option<Self>, tokio_postgres::Error> {
        let asked: [(&(dyn ToSql + Sync), Type); 2] =
            [(&name.schema, Type::TEXT), (&name.name, Type::TEXT)];
        let (relation, unique_keys) = tokio::try_join!(
            client.query_typed_opt(RELATION, &asked),
            client.query_typed(UNIQUE_KEYS, &asked),
        )?;
        let Some(relation) = relation else {
            return Ok(None);
        };
        Ok(Some(Self {
            oid: relation.try_get("oid")?,
            database: relation.try_get("database")?,
            columns: columns(&relation)?,
            unique_keys: unique_keys
                .iter()
                .map(unique_key)
                .collect::<Result<_, _>>()?,
            kind: match (
                relation.try_get("is_table")?,
                relation.try_get("has_children")?,
            ) {
                (false, _) => TableKind::NotATable,
                (true, true) => TableKind::Parent,
                (true, false) => TableKind::Alone,
            },
            has_rules: relation.try_get("has_rules")?,
            row_security: RowSecurity::from_row(&relation)?,
        }))
    }

    pub(crate) fn column(&self, name: &str) -> Option<&TableColumn> {
        self.columns.iter().find(|column| column.name == name)
    }
}

fn columns(relation: &Row) -> Result<Vec<TableColumn>, tokio_postgres::Error> {
    let names: Vec<String> = relation.try_get("columns")?;
    let type_names: Vec<String> = relation.try_get("type_names")?;
    let base_type_names: Vec<String> = relation.try_get("base_type_names")?;
    let columns = names.into_iter().zip(type_names).zip(base_type_names);
    Ok(columns
        .map(|((name, type_name), base_type_name)| TableColumn {
            name,
            type_name,
            base_type_name,
        })
        .collect())
}

fn unique_key(row: &Row) -> Result<UniqueKey, tokio_postgres::Error> {
    Ok(UniqueKey {
        columns: row.try_get("columns")?,
        is_primary: row.try_get("is_primary")?,
    })
}
