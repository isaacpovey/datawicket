-- $1 table. Those of its serial columns. Identity columns make their own
select pg_catalog.concat_ws(' ',
    pg_catalog.format('CREATE SEQUENCE %I.%I AS %s', n.nspname, c.relname, pg_catalog.format_type(s.seqtypid, null)),
    pg_catalog.format('INCREMENT %s MINVALUE %s MAXVALUE %s', s.seqincrement, s.seqmin, s.seqmax),
    pg_catalog.format('START %s CACHE %s', s.seqstart, s.seqcache),
    case when s.seqcycle then 'CYCLE' end
)
from pg_catalog.pg_depend d
join pg_catalog.pg_sequence s on s.seqrelid = d.objid
join pg_catalog.pg_class c on c.oid = d.objid
join pg_catalog.pg_namespace n on n.oid = c.relnamespace
where d.classid = 'pg_catalog.pg_class'::regclass::oid
    and d.refclassid = 'pg_catalog.pg_class'::regclass::oid
    and d.refobjid = $1
    and d.deptype = 'a'
order by c.relname
