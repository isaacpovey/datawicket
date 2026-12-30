-- One row for each name, also for those that are not there
select asked.place, s.name, o.name, rtrim(o.type), m.definition, datalength(m.definition), y.base_object_name,
    case when exists (
        select 1 from {database}sys.triggers t where t.parent_id = o.object_id and t.is_disabled = 0
    ) then 1 else 0 end,
    case when exists (
        select 1 from {database}sys.foreign_keys k
        where k.referenced_object_id = o.object_id
            and (k.delete_referential_action > 0 or k.update_referential_action > 0)
    ) then 1 else 0 end
from (values {asked}) asked (place, name)
left join {database}sys.all_objects o on o.object_id = object_id(asked.name)
left join {database}sys.schemas s on s.schema_id = o.schema_id
left join {database}sys.sql_modules m on m.object_id = o.object_id
left join {database}sys.synonyms y on y.object_id = o.object_id
