# T17 SQL completion

**Needs:** T10, T16. **Owns:** `crates/app/src/complete/sql/`.

## Goal

Suggestions good enough that you stop checking the schema. The popup is in `01-sql-console.webp`.

## Build

- Port `sql_context.rs`. Pure function: `complete(CompleteRequest { text, cursor, catalog }) -> Vec<Suggestion>`.
- After `from`, `join`, `update`, `into`: tables, views and `with` names. Current schema first, others with their schema.
- Where a column fits: columns of the tables in this statement, aliases respected. `o.` gives only that table's columns.
- After `join x on`: the whole condition from the foreign key, both directions, first in the list.
- After `column =` or `in (` for an enum: its labels, quoted.
- Functions with their arguments. Keywords last.
- Columns of a `with` query or a subquery, when they are named or can be read from the select list.
- Rank: exact start, then start of a word part (`pa` finds `placed_at`), then scattered letters. Break ties with how often you used it on this connection.
- Side panel: type, nullable, indexes, enum values, comment.
- Quote names only when Postgres needs it.
- Runs off the main thread. Results for old text are dropped.
- Hover on a table or column shows the same panel. `⌘`-click opens the table.

## Done when

- [ ] At least 80 table tests in the form `select ‸ from orders o` with the expected first suggestions, including broken half-typed SQL.
- [ ] Under 50 ms with 5,000 tables and a 2,000-line file (a benchmark in CI, with some allowance).
- [ ] After a schema change made in the app, suggestions update without a restart.
