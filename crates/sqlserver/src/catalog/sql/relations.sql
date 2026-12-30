select db_name(), s.name, o.name, rtrim(o.type), stored.row_count, stored.bytes
from sys.objects o
join sys.schemas s on s.schema_id = o.schema_id
left join (
    select p.object_id,
        sum(case when p.index_id in (0, 1) and a.type = 1 then p.rows end) row_count,
        sum(a.total_pages) * 8192 bytes
    from sys.partitions p
    join sys.allocation_units a on a.container_id = p.partition_id
    group by p.object_id
) stored on stored.object_id = o.object_id
where o.type in ('U', 'V', 'ET') and o.is_ms_shipped = 0 and o.object_id {wanted}
order by s.name, o.name
