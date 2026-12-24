-- Adapted from dbflux crates/dbflux_driver_postgres/src/driver/mod.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.
-- $1 relations at either end, or null for all of them
select
    pg_catalog.current_database()::text,
    con.conname::text,
    from_schema.nspname::text,
    from_table.relname::text,
    (
        select pg_catalog.array_agg(a.attname::text order by key.position)
        from pg_catalog.unnest(con.conkey) with ordinality as key (attnum, position)
        join pg_catalog.pg_attribute a on a.attrelid = con.conrelid and a.attnum = key.attnum
    ),
    to_schema.nspname::text,
    to_table.relname::text,
    (
        select pg_catalog.array_agg(a.attname::text order by key.position)
        from pg_catalog.unnest(con.confkey) with ordinality as key (attnum, position)
        join pg_catalog.pg_attribute a on a.attrelid = con.confrelid and a.attnum = key.attnum
    )
from pg_catalog.pg_constraint con
join pg_catalog.pg_class from_table on from_table.oid = con.conrelid
join pg_catalog.pg_namespace from_schema on from_schema.oid = from_table.relnamespace
join pg_catalog.pg_class to_table on to_table.oid = con.confrelid
join pg_catalog.pg_namespace to_schema on to_schema.oid = to_table.relnamespace
where con.contype = 'f'
    -- Postgres copies a foreign key to every partition
    and con.conparentid = 0::oid
    and ($1::oid[] is null or con.conrelid = any ($1::oid[]) or con.confrelid = any ($1::oid[]))
order by from_schema.nspname, from_table.relname, con.conname
