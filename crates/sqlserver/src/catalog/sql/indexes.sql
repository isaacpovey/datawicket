-- One row for each column. Statistics and heaps are not indexes
select i.index_id, i.name, lower(i.type_desc), i.is_unique, i.is_primary_key, i.is_disabled, i.filter_definition,
    c.name, ic.is_descending_key, ic.is_included_column,
    (
        select sum(a.total_pages) * 8192
        from sys.partitions p
        join sys.allocation_units a on a.container_id = p.partition_id
        where p.object_id = i.object_id and p.index_id = i.index_id
    ),
    i.is_unique_constraint,
    c.is_nullable,
    i.ignore_dup_key
from sys.indexes i
join sys.index_columns ic on ic.object_id = i.object_id and ic.index_id = i.index_id
join sys.columns c on c.object_id = ic.object_id and c.column_id = ic.column_id
where i.type > 0 and i.is_hypothetical = 0 and i.object_id {wanted}
order by i.is_primary_key desc, i.name, i.index_id, ic.is_included_column, ic.key_ordinal, ic.index_column_id
