use rusqlite::Connection;

use crate::StoreError;

pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_first.sql"),
    include_str!("../migrations/0002_trim_by_owner.sql"),
    include_str!("../migrations/0003_signer.sql"),
    include_str!("../migrations/0004_database.sql"),
];

/// Applies every migration the file has not had. Takes the whole list, oldest first.
pub(crate) fn migrate(connection: &mut Connection, migrations: &[&str]) -> Result<(), StoreError> {
    let applied = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let Some(pending) = migrations.get(applied..) else {
        return Err(StoreError::NewerVersion);
    };
    for (version, migration) in (applied + 1..).zip(pending) {
        let transaction = connection.transaction()?;
        transaction.execute_batch(migration)?;
        transaction.pragma_update(None, "user_version", version)?;
        transaction.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_file_made_by_migration_1_takes_migration_2() {
        let directory = tempfile::TempDir::new().unwrap();
        let path = directory.path().join("datawicket.db");
        fs::write(&path, include_bytes!("../tests/fixtures/migration_1.db")).unwrap();
        let mut connection = Connection::open(&path).unwrap();
        let first = MIGRATIONS[0];
        let second = "alter table folders add column colour text not null default 'none'";

        migrate(&mut connection, &[first, second]).unwrap();
        migrate(&mut connection, &[first, second]).unwrap();

        let folder = connection.query_row("select name, colour from folders", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        });
        assert_eq!(folder, Ok(("folder-1".to_owned(), "none".to_owned())));
    }

    #[test]
    fn a_failed_migration_leaves_the_file_as_it_was() {
        let mut connection = Connection::open_in_memory().unwrap();
        let broken = "create table half (id text) strict; not sql";
        assert!(migrate(&mut connection, &[MIGRATIONS[0], broken]).is_err());

        migrate(&mut connection, MIGRATIONS).unwrap();
        let half: bool = connection
            .query_row(
                "select exists (select 1 from sqlite_schema where name = 'half')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!half);
    }
}
