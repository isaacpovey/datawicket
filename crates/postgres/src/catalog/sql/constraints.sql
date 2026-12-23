-- $1 relation
select conname::text, pg_catalog.pg_get_constraintdef(oid)
from pg_catalog.pg_constraint
where conrelid = $1 and contype in ('c', 'x')
order by conname
