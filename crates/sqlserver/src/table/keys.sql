-- One row for each column of a key
select i.index_id, i.is_primary_key, c.name
from sys.indexes i
join sys.index_columns ic on ic.object_id = i.object_id and ic.index_id = i.index_id
join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id
where i.object_id = {table} and i.is_unique = 1 and i.is_disabled = 0 and i.is_hypothetical = 0
    and i.has_filter = 0 and ic.is_included_column = 0 and ic.key_ordinal > 0
order by i.is_primary_key desc, i.index_id, ic.key_ordinal
