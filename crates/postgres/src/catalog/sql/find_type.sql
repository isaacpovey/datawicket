-- $1 database, $2 schema, $3 name
select t.oid
from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
where $1 = pg_catalog.current_database()::text
    and n.nspname = $2
    and t.typname = $3
    and t.typtype = 'e'
