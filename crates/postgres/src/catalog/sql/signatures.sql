-- Without what no query can call, such as the functions behind types and indexes
with internals as (
    select pg_catalog.array_agg(oid) as types
    from pg_catalog.pg_type
    where typnamespace = 'pg_catalog'::regnamespace::oid
        and typname = any ('{
            internal, cstring, trigger, event_trigger, language_handler, fdw_handler,
            index_am_handler, table_am_handler, tsm_handler
        }'::text[])
)
select
    pg_catalog.concat(
        case when not pg_catalog.pg_function_is_visible(p.oid) then pg_catalog.quote_ident(n.nspname::text) || '.' end,
        pg_catalog.quote_ident(p.proname::text)
    ),
    pg_catalog.pg_get_function_arguments(p.oid),
    -- A procedure returns nothing
    coalesce(pg_catalog.pg_get_function_result(p.oid), '')
from pg_catalog.pg_proc p
join pg_catalog.pg_namespace n on n.oid = p.pronamespace
cross join internals
where (n.nspname = 'pg_catalog' or not pg_catalog.starts_with(n.nspname::text, 'pg_'))
    and n.nspname <> 'information_schema'
    and p.prorettype <> all (internals.types)
    and not p.proargtypes::oid[] operator(pg_catalog.&&) internals.types
order by p.proname, 2
