use rusqlite::{Connection, Row, types::Value};

use crate::{
    StoreError,
    migrations::{MIGRATIONS, migrate},
};

/// Of the tables that decide what an agent may do, and of their indexes. A table elsewhere in the
/// file that uses the same pages would write to them, so `sharing` has to stay 1. SQLite itself
/// reads these columns whatever their type, and text up to the first zero. So a row that would hide
/// from the comparison that way is one of them too, and never expected.
const DEFINITIONS: &str = "
    select type, name, tbl_name, sql,
        (select count(*) from sqlite_schema as other where other.rootpage = it.rootpage) as sharing
    from sqlite_schema as it
    where type <> 'trigger' and tbl_name collate nocase in
        ('connections', 'access_levels', 'agents', 'agent_connections', 'temporary_grants',
         'settings')
        or typeof(type) <> 'text'
        or typeof(tbl_name) <> 'text'
        or typeof(rootpage) <> 'integer'
        or instr(tbl_name, char(0)) > 0
    order by type, name";

/// How the app itself makes the tables. Someone who can write the file can define them so that
/// SQLite puts an old row back long after a change was saved and read back.
pub(crate) struct Definitions(Vec<[Value; 5]>);

impl Definitions {
    pub(crate) fn of_a_new_file() -> Result<Self, StoreError> {
        let mut connection = Connection::open_in_memory()?;
        migrate(&mut connection, MIGRATIONS)?;
        Self::load(&connection)
    }

    /// Holds until the end of the transaction that `connection` is in.
    pub(crate) fn require_in(&self, connection: &Connection) -> Result<(), StoreError> {
        // SQLite keeps what it once read until a number in the file changes, which can be set back.
        connection.execute_batch("pragma writable_schema = reset")?;
        let is_same = Self::load(connection)?.0 == self.0;
        is_same.then_some(()).ok_or(StoreError::TablesChanged)
    }

    fn load(connection: &Connection) -> Result<Self, StoreError> {
        let mut statement = connection.prepare(DEFINITIONS)?;
        let rows = statement.query_map([], definition)?;
        Ok(Self(rows.collect::<Result<_, _>>()?))
    }
}

fn definition(row: &Row<'_>) -> rusqlite::Result<[Value; 5]> {
    Ok([
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Otherwise an update locks everyone out.
    #[test]
    fn a_file_from_any_earlier_version_has_the_same_ones() {
        let expected = Definitions::of_a_new_file().unwrap();
        for version in 0..=MIGRATIONS.len() {
            let mut connection = Connection::open_in_memory().unwrap();
            migrate(&mut connection, &MIGRATIONS[..version]).unwrap();
            migrate(&mut connection, MIGRATIONS).unwrap();
            expected.require_in(&connection).unwrap();
        }
    }
}
