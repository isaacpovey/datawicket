-- @p0 database, @p1 schema, @p2 name
select o.object_id, rtrim(o.type)
from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where db_name() = @p0 and s.name = @p1 and o.name = @p2
