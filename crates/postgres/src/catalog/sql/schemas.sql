select pg_catalog.current_database()::text, nspname::text
from pg_catalog.pg_namespace
where not pg_catalog.starts_with(nspname::text, 'pg_') and nspname <> 'information_schema'
order by nspname
