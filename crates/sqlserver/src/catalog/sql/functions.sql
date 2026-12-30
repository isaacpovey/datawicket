-- Procedures too. One row for each parameter, where 0 is what a function returns
select db_name(), s.name, o.name, rtrim(o.type), c.parameter_id, c.name, {written type}, c.is_output
from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
left join sys.parameters c on c.object_id = o.object_id
left join sys.types t on t.user_type_id = c.user_type_id
left join sys.types b on b.user_type_id = {base type}
where o.type in ('FN', 'IF', 'TF', 'FS', 'FT', 'AF', 'P', 'PC') and o.is_ms_shipped = 0
order by s.name, o.name, c.parameter_id
