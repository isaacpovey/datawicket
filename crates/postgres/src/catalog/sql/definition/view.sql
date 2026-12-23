-- $1 view or materialized view
select pg_catalog.concat(
    case when c.relkind = 'm' then 'CREATE MATERIALIZED VIEW ' else 'CREATE VIEW ' end,
    pg_catalog.format('%I.%I', n.nspname, c.relname),
    (
        select pg_catalog.format(' WITH (%s)', pg_catalog.string_agg(
            pg_catalog.format('%I = %L', option_name, option_value), ', '
        ))
        from pg_catalog.pg_options_to_table(c.reloptions)
        having pg_catalog.count(*) > 0::int8
    ),
    E' AS\n',
    pg_catalog.rtrim(pg_catalog.pg_get_viewdef(c.oid), ';'),
    case when c.relkind = 'm' and not c.relispopulated then E'\nWITH NO DATA' end
)
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where c.oid = $1
