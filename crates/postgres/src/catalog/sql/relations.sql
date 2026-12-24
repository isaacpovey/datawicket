-- $1 relation, or null for all.
-- Sizes come from pg_class, because pg_total_relation_size waits for a table that someone has locked
with pages as (
    select oid as owner, relpages from pg_catalog.pg_class where relkind in ('r', 'm')
    union all
    select t.oid, toast.relpages
    from pg_catalog.pg_class t
    join pg_catalog.pg_class toast on toast.oid = t.reltoastrelid
    union all
    select i.indrelid, c.relpages
    from pg_catalog.pg_index i
    join pg_catalog.pg_class c on c.oid = i.indexrelid
    union all
    select t.oid, c.relpages
    from pg_catalog.pg_class t
    join pg_catalog.pg_index i on i.indrelid = t.reltoastrelid
    join pg_catalog.pg_class c on c.oid = i.indexrelid
),
sizes as (
    select owner, pg_catalog.sum(relpages::int8)::int8 * pg_catalog.current_setting('block_size')::int8 as bytes
    from pages
    group by owner
),
-- What a partitioned table holds is in its partitions
storage as (
    select
        case when c.relispartition then pg_catalog.pg_partition_root(c.oid)::oid else c.oid end as shown,
        pg_catalog.sum(c.reltuples::int8)::int8 as rows,
        pg_catalog.sum(sizes.bytes)::int8 as bytes
    from pg_catalog.pg_class c
    left join sizes on sizes.owner = c.oid
    -- -1 is a table that was never analysed
    where c.relkind in ('r', 'm', 'f') and c.reltuples >= 0::float4
    group by 1
)
select
    pg_catalog.current_database()::text,
    n.nspname::text,
    c.relname::text,
    c.relkind::text,
    storage.rows,
    storage.bytes
from pg_catalog.pg_class c
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
left join storage on storage.shown = c.oid
where ($1 is null or c.oid = $1)
    and c.relkind in ('r', 'p', 'v', 'm', 'f')
    and not c.relispartition
    and not pg_catalog.starts_with(n.nspname::text, 'pg_')
    and n.nspname <> 'information_schema'
order by n.nspname, c.relname
