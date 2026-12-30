use std::collections::BTreeSet;

use super::{
    Parsed,
    world::{Found, Sort, World, is_system},
};
use crate::{
    connection::{Client, Query, Row},
    encode::text_parameter,
    error::SqlServerError,
    sql::{Name, quoted},
};

const LOOKUP: &str = include_str!("lookup.sql");
/// A server takes 2100 parameters.
const NAMES_AT_ONCE: usize = 1_000;
/// How deep views and functions are followed, and how many in all. Names beyond that count as
/// able to do anything.
const MAX_DEPTH: usize = 16;
const MAX_NAMES: usize = 5_000;
/// The definitions of all of them together. Names beyond that count as able to do anything too.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// Asks the server about the names in some statements, and about those inside the views and
/// functions behind them.
pub(crate) async fn learn(
    client: &mut Client,
    statements: &[Parsed<'_>],
) -> Result<World, SqlServerError> {
    let mut next: BTreeSet<_> = statements.iter().flat_map(Parsed::names).collect();
    next.retain(can_be_asked);
    let mut world = World::default();
    if statements
        .iter()
        .all(|statement| statement.names().is_empty())
    {
        return Ok(world);
    }
    let rows = client
        .rows(Query::of("select db_name(), isnull(schema_name(), N'dbo')"))
        .await?;
    if let Some(row) = rows.first()
        && let (Ok(database), Ok(schema)) = (row.text(0), row.text(1))
    {
        world.database = database;
        world.schema = schema;
    }
    for _ in 0..MAX_DEPTH {
        if next.is_empty() || world.known.len() + next.len() > MAX_NAMES {
            break;
        }
        look_up(client, (&next, &mut world)).await?;
        let found = next.iter().filter_map(|name| world.found(name));
        let mut deeper: BTreeSet<_> = found.flat_map(Found::uses).collect();
        deeper.retain(|name| can_be_asked(name) && !world.known.contains_key(name));
        next = deeper;
    }
    Ok(world)
}

impl World {
    /// Counts them if there is.
    fn has_room_for(&mut self, (answers, most): (&[Option<Found>], usize)) -> bool {
        let definitions = answers.iter().flatten();
        let definitions = definitions.filter_map(|found| found.definition.as_ref());
        let bytes = self.bytes + definitions.map(String::len).sum::<usize>();
        let has_room = bytes <= most;
        if has_room {
            self.bytes = bytes;
        }
        has_room
    }
}

fn can_be_asked(name: &Name) -> bool {
    !name.is_temporary() && !is_system(name) && name.server.is_none()
}

async fn look_up(
    client: &mut Client,
    (names, world): (&BTreeSet<Name>, &mut World),
) -> Result<(), SqlServerError> {
    let mut databases: Vec<_> = names.iter().map(|name| name.database.clone()).collect();
    databases.sort();
    databases.dedup();
    for database in databases {
        let here = names.iter().filter(|name| name.database == database);
        match place(client, database.as_deref()).await? {
            Place::Open => {}
            // As with every name that is not there. What looks like a function in a database can
            // be a method of a column too.
            Place::Missing => {
                world.known.extend(here.map(|name| (name.clone(), None)));
                continue;
            }
            Place::Closed => continue,
        }
        let here: Vec<_> = here.collect();
        for asked in here.chunks(NAMES_AT_ONCE) {
            let rows = client.rows(question(database.as_deref(), asked)).await?;
            let database = database.as_ref().unwrap_or(&world.database);
            // A tab can have settings, such as `set rowcount 1` or `set showplan_all on`, with
            // which this is no answer. Unknown names count as able to do anything.
            if let Some(answers) = answers((&rows, asked.len()), database)
                && world.has_room_for((&answers, MAX_BYTES))
            {
                let names = asked.iter().map(|name| (*name).clone());
                world.known.extend(names.zip(answers));
            }
        }
    }
    Ok(())
}

enum Place {
    Open,
    Missing,
    /// Not for this user, or not for anyone right now.
    Closed,
}

/// Asked first, because an error can roll back a transaction of the user's.
async fn place(client: &mut Client, database: Option<&str>) -> Result<Place, SqlServerError> {
    let Some(database) = database else {
        return Ok(Place::Open);
    };
    let rows = client
        .rows(Query {
            sql: "select cast(db_id(@p0) as int), has_dbaccess(@p0)".to_owned(),
            parameters: vec![text_parameter(database)],
        })
        .await?;
    let Some(row) = rows.first() else {
        return Ok(Place::Closed);
    };
    Ok(match (row.optional_integer(0)?, row.optional_integer(1)?) {
        (None, _) => Place::Missing,
        (Some(_), Some(1)) => Place::Open,
        (Some(_), _) => Place::Closed,
    })
}

fn question(database: Option<&str>, names: &[&Name]) -> Query {
    let prefix = database.map_or_else(String::new, |database| format!("{}.", quoted(database)));
    let places = (0..names.len()).map(|place| format!("({place}, @p{place})"));
    let sql = LOOKUP
        .replace("{asked}", &places.collect::<Vec<_>>().join(", "))
        .replace("{database}", &prefix);
    let whole = |name: &Name| match (&prefix[..], &name.schema) {
        ("", _) => name.in_database(),
        (prefix, None) => format!("{prefix}.{}", quoted(&name.name)),
        (prefix, Some(_)) => format!("{prefix}{}", name.in_database()),
    };
    Query {
        sql,
        parameters: names
            .iter()
            .map(|name| text_parameter(&whole(name)))
            .collect(),
    }
}

/// In the order that the names were asked for. `None` if one is missing.
fn answers((rows, asked): (&[Row], usize), database: &str) -> Option<Vec<Option<Found>>> {
    let mut places = vec![None; asked];
    for row in rows {
        let place = usize::try_from(row.integer(0).ok()?).ok()?;
        *places.get_mut(place)? = Some(found(row, database).ok()?);
    }
    places.into_iter().collect()
}

/// `None` when nothing has the name.
fn found(row: &Row, database: &str) -> Result<Option<Found>, SqlServerError> {
    let Some(name) = row.optional_text(2)? else {
        return Ok(None);
    };
    let definition = row.optional_text(4)?;
    // `set textsize` cuts it off.
    let bytes = definition
        .as_ref()
        .map(|text| text.encode_utf16().count() * 2);
    let whole = row.optional_integer(5)?.map(usize::try_from);
    if whole != bytes.map(Ok) {
        return Err(SqlServerError::UnexpectedAnswer);
    }
    let base = row.optional_text(6)?;
    let sort = match (&*row.text(3)?, base) {
        (_, Some(base)) => Sort::Synonym(base),
        ("U" | "S" | "IT" | "ET", None) => Sort::Table,
        ("V", None) => Sort::View,
        ("FN" | "IF" | "TF", None) => Sort::Function,
        (_, None) => Sort::Other,
    };
    Ok(Some(Found {
        sort,
        path: vec![database.to_owned(), row.text(1)?, name],
        definition,
        has_triggers: row.flag(7)?,
        has_cascades: row.flag(8)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_definitions_share_one_limit() {
        let view = |bytes| {
            Some(Found {
                sort: Sort::View,
                path: vec![],
                definition: Some("a".repeat(bytes)),
                has_triggers: false,
                has_cascades: false,
            })
        };
        let mut world = World::default();
        assert!(world.has_room_for((&[view(4), None, view(2)], 10)));
        assert!(!world.has_room_for((&[view(5)], 10)));
        assert!(world.has_room_for((&[view(4)], 10)));
        assert!(!world.has_room_for((&[view(1)], 10)));
    }
}
