-- @p0 schema, or null for how the server finds the name by itself. @p1 name
select o.object_id, rtrim(o.type),
    case when exists (
        select 1 from sys.triggers t
        where t.parent_id = o.object_id and t.is_disabled = 0 and t.is_instead_of_trigger = 1
    ) then 1 else 0 end,
    case when exists (
        select 1 from sys.security_predicates p
        join sys.security_policies y on y.object_id = p.object_id
        where p.target_object_id = o.object_id and y.is_enabled = 1
    ) then 1 else 0 end,
    case when exists (
        select 1 from sys.indexes i
        where i.object_id = o.object_id and i.ignore_dup_key = 1 and i.is_disabled = 0
    ) then 1 else 0 end
from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
where o.type in ('U', 'V', 'ET')
    and (
        s.name = @p0 and o.name = @p1
        or @p0 is null and o.object_id = object_id(quotename(@p1))
    )
