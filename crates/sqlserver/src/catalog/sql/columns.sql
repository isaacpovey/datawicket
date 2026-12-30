-- What the default schema has comes first, because its names need no schema
select db_name(), s.name, o.name, rtrim(o.type), o.object_id,
    c.name,
    case when alias.is_alias = 1 then quotename(type_schema.name) + '.' + quotename(t.name) else written.name end,
    c.is_nullable,
    case
        when c.is_identity = 1 then concat('identity(', cast(i.seed_value as decimal(38, 0)), ', ', cast(i.increment_value as decimal(38, 0)), ')')
        when c.is_computed = 1 then concat('as ', computed.definition, case when computed.is_persisted = 1 then ' persisted' end)
        else d.definition
    end,
    case when exists (
        select 1 from sys.indexes k
        join sys.index_columns kc on kc.object_id = k.object_id and kc.index_id = k.index_id
        where k.object_id = c.object_id and k.is_primary_key = 1 and kc.column_id = c.column_id
    ) then 1 else 0 end,
    cast(comments.value as nvarchar(4000)),
    written.name,
    b.name,
    c.collation_name,
    case when c.is_identity = 1 or c.is_computed = 1 or c.generated_always_type > 0 or b.name = 'timestamp' then 1 else 0 end
from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
join sys.columns c on c.object_id = o.object_id
join sys.types t on t.user_type_id = c.user_type_id
join sys.schemas type_schema on type_schema.schema_id = t.schema_id
cross apply (select case when t.is_assembly_type = 0 and t.user_type_id <> t.system_type_id and t.is_user_defined = 1 then 1 else 0 end is_alias) alias
join sys.types b on b.user_type_id = {base type}
cross apply (
    select {written type} name
) written
left join sys.default_constraints d on d.object_id = c.default_object_id
left join sys.computed_columns computed on computed.object_id = c.object_id and computed.column_id = c.column_id
left join sys.identity_columns i on i.object_id = c.object_id and i.column_id = c.column_id
left join sys.extended_properties comments
    on comments.class = 1 and comments.major_id = c.object_id and comments.minor_id = c.column_id
    and comments.name = 'MS_Description'
where o.type in ('U', 'V', 'ET') and o.is_ms_shipped = 0 and o.object_id {wanted}
    -- Those of a graph, which no query can name
    and c.is_hidden = 0
order by case when s.name = schema_name() then 0 else 1 end, s.name, o.name, c.column_id
