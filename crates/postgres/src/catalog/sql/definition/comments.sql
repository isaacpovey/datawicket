-- $1 class of the object, $2 object. Also those on its columns, constraints and indexes
with target as (select * from pg_catalog.pg_identify_object($1::regclass::oid, $2, 0))
select pg_catalog.format('COMMENT ON %s IS %L', described.name, d.description)
from target
cross join lateral (
    select $1::regclass::oid as class, $2::oid as object, 0 as part, 0 as rank,
        pg_catalog.format('%s %s', pg_catalog.upper(target.type), target.identity) as name
    union all
    select 'pg_catalog.pg_class'::regclass::oid, $2, attnum::int4, 1,
        pg_catalog.format('COLUMN %s.%I', target.identity, attname)
    from pg_catalog.pg_attribute
    where $1::regclass::oid = 'pg_catalog.pg_class'::regclass::oid and attrelid = $2 and attnum > 0::int2
    union all
    select 'pg_catalog.pg_constraint'::regclass::oid, oid, 0, 2,
        pg_catalog.format('CONSTRAINT %I ON %s', conname, target.identity)
    from pg_catalog.pg_constraint
    where $1::regclass::oid = 'pg_catalog.pg_class'::regclass::oid and conrelid = $2
    union all
    select 'pg_catalog.pg_class'::regclass::oid, indexrelid, 0, 3,
        pg_catalog.format('INDEX %I.%I', n.nspname, c.relname)
    from pg_catalog.pg_index
    join pg_catalog.pg_class c on c.oid = indexrelid
    join pg_catalog.pg_namespace n on n.oid = c.relnamespace
    where $1::regclass::oid = 'pg_catalog.pg_class'::regclass::oid and indrelid = $2
) described
join pg_catalog.pg_description d
    on d.classoid = described.class and d.objoid = described.object and d.objsubid = described.part
order by described.rank, described.part, described.name
