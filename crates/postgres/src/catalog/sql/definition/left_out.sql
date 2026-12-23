-- $1 class of the object, $2 object. What the definition does not say
with relation as (
    select * from pg_catalog.pg_class where $1::regclass::oid = 'pg_catalog.pg_class'::regclass::oid and oid = $2
),
missing (rank, name) as (
    select 1, 'owner and privileges'
    union all
    select 2, pg_catalog.format('%s partitions', pg_catalog.count(*))
    from pg_catalog.pg_inherits
    join relation on relation.oid = inhparent and relation.relkind = 'p'
    having pg_catalog.count(*) > 0::int8
    union all
    select 3, pg_catalog.format('trigger %I', tgname)
    from pg_catalog.pg_trigger
    join relation on relation.oid = tgrelid
    where not tgisinternal
    union all
    select 4, pg_catalog.format('rule %I', rulename)
    from pg_catalog.pg_rewrite
    join relation on relation.oid = ev_class
    where rulename <> '_RETURN'
    union all
    select 5, 'row level security' from relation where relrowsecurity
    union all
    select 6, pg_catalog.format('policy %I', polname)
    from pg_catalog.pg_policy
    join relation on relation.oid = polrelid
    union all
    select 7, pg_catalog.format('statistics %I', stxname)
    from pg_catalog.pg_statistic_ext
    join relation on relation.oid = stxrelid
    union all
    select 8, 'replica identity' from relation where relreplident <> 'd' and relkind in ('r', 'p', 'm')
    union all
    select 9, 'type the table was made from' from relation where reloftype <> 0::oid
    union all
    select 10, pg_catalog.format('tablespace of %I', c.relname)
    from relation
    join pg_catalog.pg_class c
        on c.oid = relation.oid or c.oid in (select indexrelid from pg_catalog.pg_index where indrelid = relation.oid)
    where c.reltablespace <> 0::oid
    union all
    select 11, pg_catalog.format('that index %I is not valid', c.relname)
    from relation
    join pg_catalog.pg_index i on i.indrelid = relation.oid and not i.indisvalid
    join pg_catalog.pg_class c on c.oid = i.indexrelid
    union all
    select 12, pg_catalog.format('that the table is clustered on %I', c.relname)
    from relation
    join pg_catalog.pg_index i on i.indrelid = relation.oid and i.indisclustered
    join pg_catalog.pg_class c on c.oid = i.indexrelid
    union all
    select 13, 'column defaults'
    from relation
    where relkind = 'v' and exists (select from pg_catalog.pg_attrdef where adrelid = relation.oid)
)
select name from missing order by rank, name
