# T11 Postgres risk, preview and edits

**Needs:** T05. **Owns:** `crates/postgres/src/{classify,preview,edits}/`.

## Goal

Know what a statement will do before running it. This is the most security-sensitive task in the plan. Read "Labelling operations" in `02-security.md`.

## Build

**Classify**
- Parse with `pg_query` and walk the whole tree. No text matching.
- Split with the parser's own statement locations.
- Fill `objects`, `risk`, `traits` and a plain `summary` ("update orders", "drop index orders_note_idx").
- Look up functions in `pg_proc` for volatility, in the session that will run the statement. Look again for every statement, right before it runs. A cache would go stale after `set role`, a new temporary view, or a change by another session.
- A node type the walker does not know makes the statement High with `NotUnderstood`. Match every variant so a new parser version cannot add one silently.

**Preview** (never changes data, runs in `begin read only`)
- `update` or `delete` of one table, without `with`, `from`, `using` or `current of`: rewrite the tree into `select count(*)` and a sample of 20 rows, before and after, for the changed columns plus the primary key.
- Do not work out "after" for an expression that calls a volatile function. Show the expression itself.
- `insert … values` without `with`, `order by` or `limit`: show the first 20 rows. The count is an estimate with `on conflict`. When a value calls something that returns a set, such as `unnest(…)`, one written row can become many, so only the planner is asked.
- Any other `select`, `insert`, `update`, `delete` or `merge`: row estimate from `explain`. So is one that sets a part of a column (`sizes[2]`), changes a view or a table with rules, or would call something volatile through an operator or a cast to compute a sample.
- Everything else is `Unknown`, and so is a statement labelled `NotUnderstood`, which is not parsed again.
- `Unknown` too when the planner may call something volatile for the estimate, such as the check of a column's type.
- `WhenCounted` instead of an exact count when the filter can match other rows when it runs, such as one with `now()`, and `Unknown` instead of an estimate. `02-security.md` lists what that is.
- Never an exact count when anything the statement reads has row security, also behind a view, because the tab may have another role.
- 3 seconds for the whole call, connecting included, then `Matched::Unknown`.
- SQL that is rebuilt from the tree is parsed again and compared before it runs. SQL that is only shown is not.
- Also `Unknown` when the operation gets another label here than it came with. The preview has its own connection, so the tab's search path, role or temporary tables may make it mean something else.
- `DependsOnEarlier`, without asking the server, once anything before it in the source is not a plain read. Its rows may be others by then, and a name may mean another table. MongoDB does the same.

**Edits**
- `plan_edits` gives display SQL. `apply_edits` uses bound parameters in one transaction.
- Every update and delete filters on the key and on the old value of each changed column, or of every column for a delete. Old values are compared as text, with the `=` of `pg_catalog` and nulls apart: the `=` of a type says `1.0` and `1.00` are equal, `json` has none, and the search path may hold another. Key columns are compared with the `=` of their type too, so the index is used.
- A delete whose old row does not name every column of the table is refused, because a change to the others would go unnoticed. The columns are looked up again after the delete, which keeps others from changing the table.
- Planning a delete does not know the columns, but refuses a row that does not hold the key.
- Anything but one matched row means `EditConflict`, which says which edit it was, and everything rolls back.
- `Replace` is for documents and refused here.
- The SQL that is shown finds the same rows as the SQL that runs.
- Rows of a table that others inherit from cannot be updated or deleted, because the same key may be in several of them. Partitioned tables can.
- Dropping a save or a preview cancels its statement on the server.
- A table with no primary key or unique index cannot be edited. Return `Unsupported` before the user types anything: the grid knows from `describe()`, and `apply_edits` checks that the key is all of a unique index.

## Done when

- [ ] A table of at least 120 statements with expected risk, traits and objects. It includes: nested `with` changes, `explain analyze delete`, `select … into`, `select … for update`, `do $$`, `copy … to program`, `select pg_terminate_backend(1)`, `select lo_unlink(1)`, `set transaction read write`, two statements in one string, comments that hide keywords, and a quoted table named `"delete"`.
- [ ] Property test: for generated statements, one we label Read never fails with "read-only transaction" on a real server.
- [ ] A preview of a delete leaves the table unchanged, including sequences.
- [ ] Two sessions edit the same row: the second gets `EditConflict`.
