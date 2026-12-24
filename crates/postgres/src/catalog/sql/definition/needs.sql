-- $1 class of the object, $2 object. What the definition uses but does not create
with own as (
    select $1::regclass::oid as class, $2::oid as object
    union all
    select 'pg_catalog.pg_attrdef'::regclass::oid, oid from pg_catalog.pg_attrdef where adrelid = $2
    union all
    select 'pg_catalog.pg_constraint'::regclass::oid, oid from pg_catalog.pg_constraint where conrelid = $2
    union all
    select 'pg_catalog.pg_class'::regclass::oid, indexrelid from pg_catalog.pg_index where indrelid = $2
    union all
    select 'pg_catalog.pg_rewrite'::regclass::oid, oid from pg_catalog.pg_rewrite where ev_class = $2 and rulename = '_RETURN'
    union all
    select classid, objid
    from pg_catalog.pg_depend
    -- Sequences. Triggers and policies are left out
    where classid = 'pg_catalog.pg_class'::regclass::oid
        and refclassid = $1::regclass::oid and refobjid = $2 and deptype = any ('{a,i}'::"char"[])
)
select distinct pg_catalog.format('%s %s', used.type, used.identity)
from own
join pg_catalog.pg_depend d on d.classid = own.class and d.objid = own.object and d.deptype = 'n'
cross join lateral pg_catalog.pg_identify_object(d.refclassid, d.refobjid, 0) used
where not exists (select from own as part where part.class = d.refclassid and part.object = d.refobjid)
    -- A foreign key also depends on the index it points at
    and used.type <> all ('{index,partitioned index}'::text[])
    and used.identity <> all ('{pg_catalog,public}'::text[])
order by 1
