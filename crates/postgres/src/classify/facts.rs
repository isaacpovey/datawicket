use datawicket_core::catalog::ObjectKind;
use tokio_postgres::{
    Client, Row,
    types::{ToSql, Type},
};

use super::contents::Name;

const REACHED: &str = include_str!("reached.sql");
/// `set` can change how the server reads text. The parser always reads it the default way.
///
/// It also turns off compiling, which would take half a second for a query of two milliseconds.
const SETTINGS: &str = "
    select
        pg_catalog.current_database()::pg_catalog.text as database,
        pg_catalog.current_schema()::pg_catalog.text as schema,
        pg_catalog.current_setting('standard_conforming_strings')
            operator(pg_catalog.=) 'on' as backslashes_are_plain,
        pg_catalog.current_setting('client_encoding') operator(pg_catalog.=) 'UTF8'
            and pg_catalog.current_setting('server_encoding') operator(pg_catalog.=) 'UTF8'
            as is_utf8,
        pg_catalog.set_config('datawicket.jit', pg_catalog.current_setting('jit'), false),
        pg_catalog.set_config('jit', 'off', false)";
const RESTORE_COMPILING: &str = "
    select pg_catalog.set_config('jit', pg_catalog.current_setting('datawicket.jit'), false)";

/// What the server says about the names in a statement, at the moment of asking.
pub(crate) struct Facts {
    pub settings: Settings,
    pub reached: Vec<Reached>,
}

pub(crate) struct Settings {
    pub database: String,
    pub schema: Option<String>,
    pub backslashes_are_plain: bool,
    pub is_utf8: bool,
}

/// Something the server would run or read because of a name.
pub(crate) struct Reached {
    /// The index of that name. `None` for a cast that can apply to any statement.
    pub place: Option<usize>,
    pub thing: Thing,
}

pub(crate) enum Thing {
    Function(Function),
    Relation(Relation),
    /// A view that says `for update`.
    RowLock,
    Type,
}

#[derive(Debug, Clone)]
pub(crate) struct Function {
    pub name: String,
    pub origin: Origin,
    pub is_volatile: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    BuiltIn,
    /// Such as `plpgsql`, which cannot reach outside the database by itself.
    TrustedLanguage,
    /// Such as `c`, which can do anything the server's process can.
    UntrustedLanguage,
}

pub(crate) struct Relation {
    pub schema: String,
    pub name: String,
    pub kind: RelationKind,
    /// The name itself, and not something behind it.
    pub is_named: bool,
    /// Has a trigger or a rule.
    pub reacts_to_changes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RelationKind {
    Table,
    ForeignTable,
    View,
    MaterializedView,
    CompositeType,
}

impl From<RelationKind> for ObjectKind {
    fn from(kind: RelationKind) -> Self {
        match kind {
            RelationKind::Table | RelationKind::ForeignTable => Self::Table,
            RelationKind::View => Self::View,
            RelationKind::MaterializedView => Self::MaterializedView,
            RelationKind::CompositeType => Self::Type,
        }
    }
}

impl Facts {
    /// Runs on the connection that will run the statement, because the answers depend on its
    /// search path, its role and its temporary objects.
    pub(crate) async fn look_up(
        client: &Client,
        names: &[Name],
    ) -> Result<Self, tokio_postgres::Error> {
        let kinds: Vec<_> = names.iter().map(|name| name.kind.as_str()).collect();
        let schemas: Vec<_> = names.iter().map(|name| name.schema.as_deref()).collect();
        let texts: Vec<_> = names.iter().map(|name| name.name.as_str()).collect();
        let asked: [(&(dyn ToSql + Sync), Type); 3] = [
            (&kinds, Type::TEXT_ARRAY),
            (&schemas, Type::TEXT_ARRAY),
            (&texts, Type::TEXT_ARRAY),
        ];
        // They are sent in this order and without waiting for each other.
        let (settings, reached, _) = tokio::try_join!(
            client.query_typed_one(SETTINGS, &[]),
            client.query_typed(REACHED, &asked),
            client.query_typed(RESTORE_COMPILING, &[]),
        )?;
        Ok(Self {
            settings: Settings::from_row(&settings)?,
            reached: reached
                .iter()
                .map(Reached::from_row)
                .collect::<Result<_, _>>()?,
        })
    }

    pub(crate) fn calls_volatile(&self) -> bool {
        self.reached.iter().any(|reached| match &reached.thing {
            Thing::Function(function) => function.is_volatile,
            Thing::Relation(_) | Thing::RowLock | Thing::Type => false,
        })
    }
}

impl Settings {
    fn from_row(row: &Row) -> Result<Self, tokio_postgres::Error> {
        Ok(Self {
            database: row.try_get("database")?,
            schema: row.try_get("schema")?,
            backslashes_are_plain: row.try_get("backslashes_are_plain")?,
            is_utf8: row.try_get("is_utf8")?,
        })
    }
}

impl Reached {
    fn from_row(row: &Row) -> Result<Self, tokio_postgres::Error> {
        let place: Option<i64> = row.try_get("place")?;
        let function: Option<String> = row.try_get("function")?;
        let relation: Option<String> = row.try_get("relation")?;
        let thing = match (function, relation) {
            (Some(name), _) => Thing::Function(Function {
                name,
                origin: origin(row.try_get("origin")?),
                is_volatile: row.try_get("is_volatile")?,
            }),
            (None, Some(name)) => Thing::Relation(Relation {
                schema: row.try_get("schema")?,
                name,
                kind: relation_kind(row.try_get("relation_kind")?),
                is_named: row.try_get("is_named")?,
                reacts_to_changes: row.try_get("reacts_to_changes")?,
            }),
            (None, None) if row.try_get("locks_rows")? => Thing::RowLock,
            (None, None) => Thing::Type,
        };
        Ok(Self {
            // Postgres counts from one.
            place: place.and_then(|place| usize::try_from(place - 1).ok()),
            thing,
        })
    }
}

fn origin(origin: &str) -> Origin {
    match origin {
        "built_in" => Origin::BuiltIn,
        "trusted_language" => Origin::TrustedLanguage,
        _ => Origin::UntrustedLanguage,
    }
}

/// `pg_class.relkind`. Sequences and partitioned tables can be read like tables.
fn relation_kind(kind: &str) -> RelationKind {
    match kind {
        "v" => RelationKind::View,
        "m" => RelationKind::MaterializedView,
        "f" => RelationKind::ForeignTable,
        "c" => RelationKind::CompositeType,
        _ => RelationKind::Table,
    }
}
