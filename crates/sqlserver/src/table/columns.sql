select c.name, c.is_nullable,
    {written type},
    b.name,
    c.collation_name,
    case when c.is_identity = 1 or c.is_computed = 1 or c.generated_always_type > 0 or b.name = 'timestamp' then 1 else 0 end,
    has_perms_by_name(quotename(object_schema_name(c.object_id)) + '.' + quotename(object_name(c.object_id)), 'OBJECT', 'SELECT', c.name, 'COLUMN')
from sys.columns c
join sys.types t on t.user_type_id = c.user_type_id
join sys.types b on b.user_type_id = {base type}
where c.object_id = {table} and c.is_hidden = 0
order by c.column_id
