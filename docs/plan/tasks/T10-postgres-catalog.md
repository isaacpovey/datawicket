# T10 Postgres catalog

**Needs:** T05. **Owns:** `crates/postgres/src/catalog/`.

## Goal

The reading half of `Session` that is not a user's query: `catalog`, `describe`, `definition`, `completion_data`, `browse`.

## Build

- `catalog()`: schemas, tables (partitioned parents once, partitions hidden), views, materialized views, functions, enum types, with estimated rows and size. One round trip for each kind, all at once. System schemas are left out.
- `describe()`: columns with type as Postgres prints it (`format_type`), nullable, default, identity or generated, primary key, enum labels, comments; indexes with definition, size and scans; foreign keys in **both** directions; check and exclusion constraints.
- `reltuples` of -1 means never analysed. Return `None`, not a number.
- `definition()`: the SQL behind "Copy as SQL", for tables with their indexes and constraints, views, and functions.
- `completion_data()`: every table, column, foreign key and function signature, for T17.
- `browse()`: page by key, never by offset. Without a sort, newest first by primary key. The filter is parsed with `pg_query` as one expression and put back from the tree, so `1=1; drop table x` is an error. With no unique key, fall back to `ctid` order.
- Browsing runs in `begin read only`.
- Start from the dbflux queries. Read from `pg_catalog`, not `information_schema`, which is slow and hides objects.

## Done when

- [ ] Integration tests on 14 and 18 with the `shop` seed plus: a composite key, a partitioned table, a generated column, mixed-case names, two schemas with the same table name.
- [ ] A database with 5,000 tables loads its catalog in under 1 s on a local server.
- [ ] `definition` output runs on an empty database and describes the same.
- [ ] `browse` neither repeats nor skips rows while another session inserts. Nulls in the sort column work.
- [ ] A user without rights to a table still gets the rest.
