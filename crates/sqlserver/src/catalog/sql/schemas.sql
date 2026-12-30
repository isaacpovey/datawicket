-- Without the server's own, which includes one for each fixed role
select db_name(), name
from sys.schemas
where schema_id < 16384 and name not in ('sys', 'INFORMATION_SCHEMA', 'guest')
order by name
