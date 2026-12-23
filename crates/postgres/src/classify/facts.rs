use std::ops::Range;

use datawicket_core::catalog::ObjectKind;
use tokio_postgres::{
    Client, Row,
    types::{ToSql, Type},
};

use super::contents::{Action, Execution, Name};
use crate::table::RowSecurity;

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
#[derive(Clone)]
pub(crate) struct Facts {
    pub settings: Settings,
    pub reached: Vec<Reached>,
}

#[derive(Clone)]
pub(crate) struct Settings {
    pub database: String,
    pub schema: Option<String>,
    pub backslashes_are_plain: bool,
    pub is_utf8: bool,
}

/// Something the server may run or read because of a name. A relation is the one that the
/// name stands for. Functions, operators and types are everything of that name.
#[derive(Clone)]
pub(crate) struct Reached {
    /// The index of that name. `None` for a cast that can apply to any statement.
    pub place: Option<usize>,
    pub thing: Thing,
}

#[derive(Clone)]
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
    /// Called for the check of a type, which the server may do while it only plans.
    pub in_check: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    BuiltIn,
    /// Such as `plpgsql`, which cannot reach outside the database by itself.
    TrustedLanguage,
    /// Such as `c`, which can do anything the server's process can.
    UntrustedLanguage,
}

#[derive(Clone)]
pub(crate) struct Relation {
    pub schema: String,
    pub name: String,
    pub kind: RelationKind,
    /// What the name stands for, and not something behind that.
    pub is_resolved: bool,
    pub row_security: RowSecurity,
    /// Actions that may do more than they say, because of a trigger, a rule, a foreign key that
    /// cascades, or because the relation stands for other tables.
    pub passes_on: Vec<Action>,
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
        Self::ask(client, &[names]).await
    }

    /// Asks once for many statements. Returns what belongs to each.
    pub(crate) async fn look_up_each(
        client: &Client,
        statements: &[&[Name]],
    ) -> Result<Vec<Self>, tokio_postgres::Error> {
        let all = Self::ask(client, statements).await?;
        let mut start = 0;
        Ok(statements
            .iter()
            .map(|names| {
                let places = start..start + names.len();
                start = places.end;
                all.of(&places)
            })
            .collect())
    }

    async fn ask(client: &Client, statements: &[&[Name]]) -> Result<Self, tokio_postgres::Error> {
        let names = || statements.iter().copied().flatten();
        let kinds: Vec<_> = names().map(|name| name.kind.as_str()).collect();
        let schemas: Vec<_> = names().map(|name| name.schema.as_deref()).collect();
        let texts: Vec<_> = names().map(|name| name.name.as_str()).collect();
        let owners: Vec<_> = (0_i32..)
            .zip(statements)
            .flat_map(|(statement, names)| names.iter().map(move |_| statement))
            .collect();
        let asked: [(&(dyn ToSql + Sync), Type); 4] = [
            (&kinds, Type::TEXT_ARRAY),
            (&schemas, Type::TEXT_ARRAY),
            (&texts, Type::TEXT_ARRAY),
            (&owners, Type::INT4_ARRAY),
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

    /// What belongs to the names at `places`, and to no name at all.
    fn of(&self, places: &Range<usize>) -> Self {
        let reached = self.reached.iter().filter_map(|reached| {
            let place = match reached.place {
                Some(place) if places.contains(&place) => Some(place - places.start),
                Some(_) => return None,
                None => None,
            };
            Some(Reached {
                place,
                thing: reached.thing.clone(),
            })
        });
        Self {
            settings: self.settings.clone(),
            reached: reached.collect(),
        }
    }

    /// Whether a statement with these names may call a volatile function.
    pub(crate) fn may_call_volatile(&self, execution: Execution) -> bool {
        self.reached.iter().any(|reached| match &reached.thing {
            Thing::Function(function) => function.may_run(execution) && function.is_volatile,
            Thing::Relation(_) | Thing::RowLock | Thing::Type => false,
        })
    }

    /// Of everything a statement with these names reads, behind views too.
    pub(crate) fn row_security(&self) -> RowSecurity {
        let is_enabled = self.reached.iter().any(|reached| {
            matches!(&reached.thing, Thing::Relation(relation) if relation.row_security == RowSecurity::Enabled)
        });
        match is_enabled {
            true => RowSecurity::Enabled,
            false => RowSecurity::Disabled,
        }
    }
}

impl Function {
    /// The planner calls functions to learn their result, but no volatile ones. The checks of
    /// a type it runs when it turns text into a value.
    pub(crate) fn may_run(&self, execution: Execution) -> bool {
        match execution {
            Execution::Runs => true,
            Execution::OnlyPlanned => !self.is_volatile || self.in_check,
        }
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
                in_check: row.try_get("in_check")?,
            }),
            (None, Some(name)) => Thing::Relation(Relation {
                schema: row.try_get("schema")?,
                name,
                kind: relation_kind(row.try_get("relation_kind")?),
                is_resolved: row.try_get("is_resolved")?,
                row_security: RowSecurity::from_row(row)?,
                passes_on: passes_on(row)?,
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

fn passes_on(row: &Row) -> Result<Vec<Action>, tokio_postgres::Error> {
    let every_change: bool = row.try_get("passes_changes_on")?;
    let actions = [
        (Action::Insert, false),
        (Action::Update, row.try_get("cascades_updates")?),
        (Action::Delete, row.try_get("cascades_deletes")?),
        // The statement itself says whether it cascades.
        (Action::Truncate, false),
    ];
    Ok(actions
        .into_iter()
        .filter(|(_, cascades)| every_change || *cascades)
        .map(|(action, _)| action)
        .collect())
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
