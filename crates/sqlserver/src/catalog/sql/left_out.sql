-- What the definition of a table does not have
select 'trigger ' + quotename(name) from sys.triggers where parent_id {wanted}
union all
select 'partitions' from sys.indexes i
join sys.data_spaces d on d.data_space_id = i.data_space_id
where d.type = 'PS' and i.index_id < 2 and i.object_id {wanted}
union all
select 'history of rows' from sys.tables where temporal_type = 2 and object_id {wanted}
union all
select 'memory optimisation' from sys.tables where is_memory_optimized = 1 and object_id {wanted}
union all
select 'that ' + quotename(name) + ' is off' from (
    select name, parent_object_id, is_disabled from sys.foreign_keys
    union all
    select name, parent_object_id, is_disabled from sys.check_constraints
) checks where is_disabled = 1 and parent_object_id {wanted}
