-- One row for each column
select k.object_id, db_name(), k.name, from_schema.name, from_table.name, from_column.name,
    to_schema.name, to_table.name, to_column.name,
    k.delete_referential_action_desc, k.update_referential_action_desc
from sys.foreign_keys k
join sys.foreign_key_columns c on c.constraint_object_id = k.object_id
join sys.tables from_table on from_table.object_id = k.parent_object_id
join sys.schemas from_schema on from_schema.schema_id = from_table.schema_id
join sys.columns from_column on from_column.object_id = c.parent_object_id and from_column.column_id = c.parent_column_id
join sys.tables to_table on to_table.object_id = k.referenced_object_id
join sys.schemas to_schema on to_schema.schema_id = to_table.schema_id
join sys.columns to_column on to_column.object_id = c.referenced_object_id and to_column.column_id = c.referenced_column_id
where k.parent_object_id {wanted} or k.referenced_object_id {wanted}
order by from_schema.name, from_table.name, k.name, k.object_id, c.constraint_column_id
