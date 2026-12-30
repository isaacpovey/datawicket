select cast(value as nvarchar(4000))
from sys.extended_properties
where class = 1 and minor_id = 0 and name = 'MS_Description' and major_id {wanted}
