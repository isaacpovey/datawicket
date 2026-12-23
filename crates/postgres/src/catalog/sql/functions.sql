-- $1 database, $2 schema, $3 name, or nulls for all but the server's own.
-- The arguments are part of the name, because functions may share one
select
    pg_catalog.current_database()::text,
    n.nspname::text,
    named.name,
    p.oid,
    p.prokind::text
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
cross join lateral (
    select pg_catalog.concat(p.proname, '(', pg_catalog.pg_get_function_identity_arguments(p.oid), ')') as name
) named
where $1 is null and not pg_catalog.starts_with(n.nspname::text, 'pg_') and n.nspname <> 'information_schema'
    or $1 = pg_catalog.current_database()::text and n.nspname = $2 and named.name = $3
order by n.nspname, named.name
