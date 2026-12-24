-- $1 relation. How to tell its rows apart: a unique key, or where they are stored
with recursive family as (
    select $1::oid as oid
    union
    select inhrelid from pg_catalog.pg_inherits join family on family.oid = inhparent
)
select
    pg_catalog.count(*) > 1::int8,
    -- Views have no ctid, and other servers may give any ctid they like
    pg_catalog.bool_and(c.relkind in ('r', 'p', 'm')) and pg_catalog.has_table_privilege($1, 'select'),
    -- A unique index says nothing about rows in tables that inherit from this one
    case when pg_catalog.count(*) = 1::int8 or pg_catalog.bool_or(c.relkind = 'p') then coalesce((
        select pg_catalog.array_agg(a.attname::text order by key.position)
        from (
            select i.indkey::int2[] as columns, i.indnkeyatts
            from pg_catalog.pg_index i
            where i.indrelid = $1
                and i.indisunique
                and i.indisvalid
                and i.indimmediate
                and i.indpred is null
                and not exists (
                    select from pg_catalog.generate_series(0, i.indnkeyatts - 1) as part
                    left join pg_catalog.pg_attribute a on a.attrelid = $1 and a.attnum = i.indkey[part]
                    left join pg_catalog.pg_constraint unchecked
                        on unchecked.conrelid = $1 and unchecked.contype = 'n'
                        and unchecked.conkey[1] = a.attnum and not unchecked.convalidated
                    left join pg_catalog.pg_type t on t.oid = a.atttypid
                    -- The one that order by uses
                    left join pg_catalog.pg_opclass own
                        on own.opcdefault
                        and own.opcintype = case t.typtype when 'd' then t.typbasetype else t.oid end
                        and own.opcmethod = (select oid from pg_catalog.pg_am where amname = 'btree')
                    where a.attnotnull is not true
                        or i.indcollation[part] <> a.attcollation
                        or i.indclass[part] <> own.oid
                        or a.attnum < 1::int2
                        or unchecked.oid is not null
                        or not pg_catalog.has_column_privilege($1, a.attnum, 'select')
                )
            order by not i.indisprimary, i.indnkeyatts, i.indexrelid
            limit 1
        ) as unique_index
        cross join pg_catalog.unnest(unique_index.columns) with ordinality as key (attnum, position)
        join pg_catalog.pg_attribute a on a.attrelid = $1 and a.attnum = key.attnum
        where key.position <= unique_index.indnkeyatts::int8
    ), '{}'::text[]) else '{}'::text[] end
from family
join pg_catalog.pg_class c on c.oid = family.oid
