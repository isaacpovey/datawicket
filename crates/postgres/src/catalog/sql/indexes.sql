-- $1 relation
select
    c.relname::text,
    pg_catalog.pg_get_indexdef(i.indexrelid),
    i.indisunique,
    -- An index on a partitioned table holds nothing itself
    case when c.relkind = 'i' then c.relpages::int8 * pg_catalog.current_setting('block_size')::int8 end,
    case when c.relkind = 'i' then pg_catalog.pg_stat_get_numscans(i.indexrelid) end
from pg_catalog.pg_index i
join pg_catalog.pg_class c on c.oid = i.indexrelid
where i.indrelid = $1
order by not i.indisprimary, c.relname
