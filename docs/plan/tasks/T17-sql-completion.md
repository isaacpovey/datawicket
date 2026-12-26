# T17 SQL completion

**Needs:** T10, T16. **Owns:** `crates/app/src/complete/sql/`.

## Goal

Suggestions good enough that you stop checking the schema. The popup is in `01-sql-console.webp`.

## Build

- Pure function: `complete(CompleteRequest { text, cursor, catalog, usage }) -> Vec<Suggestion>`. Written fresh, on a small token reader that copes with half-typed text. dbflux's `sql_context.rs` finds the clause and the tables, but not the columns of a subquery or what a value is compared with.
- The popup, its keys and the names of each connection sit in `crates/app/src/complete/`, for T19 to use too.
- After `from`, `join`, `update`, `into`: tables, views and `with` names. Current schema first, others with their schema. A name without a schema only stands for a table on the search path that the connection starts with, or in the schema that the tab chose. A later `set search_path` is not followed. Choosing one does not load the names again. Functions are written as the default search path needs them, also after a choice.
- Where a column fits: columns of the tables in this statement, aliases respected. `o.` gives only that table's columns.
- After `join x on`: the whole condition from the foreign key, both directions, first in the list.
- After `column =` or `in (` for an enum: its labels, quoted.
- Functions with their arguments. Keywords last.
- Columns of a `with` query or a subquery, when they are named or can be read from the select list.
- Rank: exact start, then start of a word part (`pa` finds `placed_at`), then scattered letters. Break ties with how often you used it on this connection, counted in the first 10,000 characters of the newest 500 history entries.
- Side panel: type, nullable, indexes, enum values, comment.
- Quote names only when Postgres needs it, with the functions `datawicket-postgres` exposes. A second SQL engine moves them behind the `Engine` trait.
- Runs off the main thread. Results for old text are dropped.
- The list opens after a letter, a dot, or where the answer is a table, a join condition or an enum label. `⌃Space` asks for it anywhere. `↵` or `⇥` accepts, `esc` closes.
- Names load once per connection, when it is open. `KnownNames` of the search (T22) asks the server, and both use its answer. Typing never opens a connection. They load again after a reconnect, and after any run that changes the schema or whose effects are unknown. Nothing polls, so changes made outside the app show up at the next of these.
- Hover on a table or column shows the same panel. `⌘`-click opens the table.

## Done when

- [ ] At least 80 table tests in the form `select ‸ from orders o` with the expected first suggestions, including broken half-typed SQL.
- [ ] Under 50 ms with 5,000 tables and a 2,000-line file (a benchmark in CI, with some allowance).
- [ ] After a schema change made in the app, suggestions update without a restart.
