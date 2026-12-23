-- $1 relation. The columns the user may read, and the schema of the operators that agree with order by
with recursive base as (
    select a.attnum, t.oid, t.typbasetype
    from pg_catalog.pg_attribute a
    join pg_catalog.pg_type t on t.oid = a.atttypid
    where a.attrelid = $1 and a.attnum > 0::int2 and not a.attisdropped
    union all
    select base.attnum, t.oid, t.typbasetype
    from base
    join pg_catalog.pg_type t on t.oid = base.typbasetype
),
-- As GetDefaultOpClass in the server finds it
ordering as (
    select distinct on (base.attnum) base.attnum, opc.opcfamily, opc.opcintype
    from base
    join pg_catalog.pg_type t on t.oid = base.oid
    join pg_catalog.pg_opclass opc on opc.opcdefault
    join pg_catalog.pg_am am on am.oid = opc.opcmethod and am.amname = 'btree'
    join pg_catalog.pg_type input on input.oid = opc.opcintype
    where base.typbasetype = 0::oid
        and (
            opc.opcintype = t.oid
            or opc.opcintype = case
                when t.typtype = 'e' then 'anyenum'::regtype::oid
                when t.typtype = 'r' then 'anyrange'::regtype::oid
                when t.typtype = 'm' then 'anymultirange'::regtype::oid
                when t.typcategory = 'A' then 'anyarray'::regtype::oid
            end
            or exists (
                select from pg_catalog.pg_cast
                where castsource = t.oid and casttarget = opc.opcintype and castmethod = 'b' and castcontext = 'i'
            )
        )
    order by base.attnum, opc.opcintype <> t.oid, not input.typispreferred
)
select
    a.attname::text,
    a.atttypid,
    not a.attnotnull or exists (
        select from pg_catalog.pg_constraint
        where conrelid = $1 and contype = 'n' and conkey[1] = a.attnum and not convalidated
    ),
    operators.schema
from pg_catalog.pg_attribute a
left join ordering on ordering.attnum = a.attnum
left join lateral (
    select pg_catalog.min(n.nspname::text) as schema
    from pg_catalog.pg_amop
    join pg_catalog.pg_operator o on o.oid = amopopr
    join pg_catalog.pg_namespace n on n.oid = o.oprnamespace
    where amopfamily = ordering.opcfamily
        and amoplefttype = ordering.opcintype
        and amoprighttype = ordering.opcintype
        and o.oprname = any ('{<,<=,>=,>}'::text[])
    having pg_catalog.count(*) = 4::int8 and pg_catalog.min(n.nspname::text) = pg_catalog.max(n.nspname::text)
) operators on true
where a.attrelid = $1
    and a.attnum > 0::int2
    and not a.attisdropped
    and pg_catalog.has_column_privilege($1, a.attnum, 'select')
order by a.attnum
