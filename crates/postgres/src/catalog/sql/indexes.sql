-- $1 relation
select
    c.relname::text,
    definition,
    -- The names in the start can hold anything, so nothing can be looked for
    pg_catalog.substr(definition, pg_catalog.length(start) + 1),
    array(
        select a.attname::text
        from pg_catalog.unnest(i.indkey::int2[]) with ordinality as key (number, place)
        -- 0 is an expression
        left join pg_catalog.pg_attribute a on a.attrelid = i.indrelid and a.attnum = key.number
        where key.place <= i.indnkeyatts::int8
        order by key.place
    ),
    i.indisunique,
    -- An index on a partitioned table holds nothing itself
    case when c.relkind = 'i' then c.relpages::int8 * pg_catalog.current_setting('block_size')::int8 end,
    case
        when c.relkind = 'i' and pg_catalog.current_setting('track_counts')::boolean
            then pg_catalog.pg_stat_get_numscans(i.indexrelid)
    end,
    pg_catalog.date_part('epoch', pg_catalog.pg_stat_get_db_stat_reset_time(d.oid))::int8,
    i.indisexclusion,
    i.indisvalid,
    i.indpred is not null
from pg_catalog.pg_index i
join pg_catalog.pg_class c on c.oid = i.indexrelid
join pg_catalog.pg_class t on t.oid = i.indrelid
join pg_catalog.pg_namespace n on n.oid = t.relnamespace
join pg_catalog.pg_database d on d.datname = pg_catalog.current_database()
cross join lateral (
    select
        pg_catalog.pg_get_indexdef(i.indexrelid) as definition,
        pg_catalog.format(
            'CREATE %sINDEX %I ON %s%I.%I USING ',
            case when i.indisunique then 'UNIQUE ' end,
            c.relname,
            case when c.relkind = 'I' then 'ONLY ' end,
            n.nspname,
            t.relname
        ) as start
) as written
where i.indrelid = $1
order by not i.indisprimary, c.relname
