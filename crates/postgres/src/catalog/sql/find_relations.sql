-- $1 databases, $2 schemas, $3 names
select c.oid, c.relkind::text
from rows from (
    pg_catalog.unnest($1::text[]), pg_catalog.unnest($2::text[]), pg_catalog.unnest($3::text[])
) as wanted (database, schema, name)
join pg_catalog.pg_namespace n on n.nspname = wanted.schema
join pg_catalog.pg_class c on c.relnamespace = n.oid and c.relname = wanted.name
where wanted.database = pg_catalog.current_database()::text
    and c.relkind in ('r', 'p', 'v', 'm', 'f')
