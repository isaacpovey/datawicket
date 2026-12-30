b.name + case
    when b.name in ('varchar', 'char', 'varbinary', 'binary', 'nvarchar', 'nchar') and c.max_length = -1 then '(max)'
    when b.name in ('varchar', 'char', 'varbinary', 'binary') then concat('(', c.max_length, ')')
    when b.name in ('nvarchar', 'nchar') then concat('(', c.max_length / 2, ')')
    when b.name in ('decimal', 'numeric') then concat('(', c.precision, ', ', c.scale, ')')
    when b.name in ('datetime2', 'datetimeoffset', 'time') then concat('(', c.scale, ')')
    -- Eight bytes come before its numbers
    when b.name = 'vector' then concat('(', (c.max_length - 8) / 4, ')')
    else ''
end
