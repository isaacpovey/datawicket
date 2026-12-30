-- Needs a right that many users do not have
select u.index_id, sum(u.user_seeks + u.user_scans + u.user_lookups),
    datediff_big(second, '19700101', dateadd(minute, datediff(minute, getdate(), getutcdate()), max(info.sqlserver_start_time)))
from sys.dm_db_index_usage_stats u
cross join sys.dm_os_sys_info info
where u.database_id = db_id() and u.object_id {wanted}
group by u.index_id
