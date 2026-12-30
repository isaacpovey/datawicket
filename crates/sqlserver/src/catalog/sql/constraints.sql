select name, 'check ' + definition
from sys.check_constraints
where parent_object_id {wanted}
    -- Only for users who may see how the table was made
    and definition is not null
order by name
