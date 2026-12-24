# T10 Postgres catalog

**Needs:** T05, T11. **Owns:** `crates/postgres/src/catalog/`.

## Goal

The reading half of `Session` that is not a user's query: `catalog`, `describe`, `definition`, `completion_data`, `browse`.

## Build

- `catalog()`: schemas, tables (partitioned parents once, partitions hidden), views, materialized views, functions, enum types, with estimated rows and size. Sizes come from `pg_class`, as old as the last vacuum or analyze, because `pg_total_relation_size` waits for every table that someone has locked. One round trip for each kind, all at once. System schemas are left out.
- `describe()`: columns with type as Postgres prints it (`format_type`), nullable, default, identity or generated, primary key, enum labels, comments; indexes with definition, size and scans, without scans when the server does not count them; foreign keys in **both** directions; check and exclusion constraints. An object of another kind than the one asked for is not there: a view can take the name of a table.
- `reltuples` of -1 means never analysed. Return `None`, not a number. A partitioned table shows the sum of the partitions that have an estimate. Empty partitions made in advance are never analysed, so one unknown must not hide the rest.
- `definition()`: the SQL behind "Copy as SQL", for tables with their indexes and constraints, views, functions and enum types. Notes at the top say what was left out, such as triggers, and what must exist first.
- `completion_data()`: every table, column, foreign key and function signature, and the search path, for T17, and which functions the database has itself, for T22. Without column defaults, because reading them waits for locked tables too.
- `browse()`: page by key, never by offset. Without a sort, newest first by primary key. The filter is parsed with `pg_query` as one expression and put back from the tree, so `1=1; drop table x` is an error. With no unique key, fall back to `ctid` order. Views and foreign tables have neither, so they show the first page only.
- Browsing runs in `begin read only`, and only when T11 labels the page a `Read`.
- `count()`: the exact number of rows, for a filter that `browse()` takes. It passes the same checks and has the same 30 seconds.
- `filter_source()` writes a filter for `browse()` from columns and values. "Is not" keeps rows where the value is null. Null is written as `is not distinct from null`, because `is null` is also true for a composite value with only nulls in it. JSON, arrays and types without a value of ours are compared as text. What it writes must parse back to the same tree. It cannot name a part of a column, and columns have one type, so both are refused.
- Start from the dbflux queries. Read from `pg_catalog`, not `information_schema`, which is slow and hides objects.

## Done when

- [ ] Integration tests on 14 and 18 with the `shop` seed plus: a composite key, a partitioned table, a generated column, mixed-case names, two schemas with the same table name.
- [ ] A database with 5,000 tables loads its catalog in under 1 s on a local server.
- [ ] `definition` output runs on an empty database and describes the same.
- [ ] `browse` neither repeats nor skips rows while another session inserts. Nulls in the sort column work.
- [ ] A user without rights to a table still gets the rest.
