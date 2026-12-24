-- $1 type
select pg_catalog.format('CREATE TYPE %I.%I AS ENUM (%s)', n.nspname, t.typname, (
    select pg_catalog.string_agg(pg_catalog.quote_literal(enumlabel::text), ', ' order by enumsortorder)
    from pg_catalog.pg_enum
    where enumtypid = $1
))
from pg_catalog.pg_type t
join pg_catalog.pg_namespace n on n.oid = t.typnamespace
where t.oid = $1
