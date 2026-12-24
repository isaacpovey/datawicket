-- `$1` is a schema or null, `$2` a table. Every name has its schema, because this runs with
-- the user's search path.
select
    pg_class.oid,
    pg_catalog.current_database()::pg_catalog.text as database,
    pg_class.relkind operator(pg_catalog.=) any (array['r', 'p']::pg_catalog."char"[]) as is_table,
    pg_class.relhasrules as has_rules,
    pg_class.relkind operator(pg_catalog.=) 'r' and exists (
        select from pg_catalog.pg_inherits
        where pg_inherits.inhparent operator(pg_catalog.=) pg_class.oid
    ) as has_children,
    pg_class.relrowsecurity as has_row_security,
    pg_catalog.array_agg(pg_attribute.attname::pg_catalog.text order by pg_attribute.attnum) as columns,
    pg_catalog.array_agg(
        pg_catalog.format_type(
            pg_attribute.atttypid,
            -- A cast to `varchar(3)` or `bit(3)` changes the length, where saving would fail.
            case
                when pg_attribute.atttypid operator(pg_catalog.=) any
                    (array[1042, 1043, 1560, 1562]::pg_catalog.oid[]) then -1
                else pg_attribute.atttypmod
            end
        )
        order by pg_attribute.attnum
    ) as type_names,
    pg_catalog.array_agg(
        pg_catalog.format_type(pg_attribute.atttypid, -1) order by pg_attribute.attnum
    ) as base_type_names
from pg_catalog.pg_class
join pg_catalog.pg_attribute on pg_attribute.attrelid operator(pg_catalog.=) pg_class.oid
where pg_class.oid operator(pg_catalog.=) pg_catalog.to_regclass(
        case when $1::pg_catalog.text is null then ''
            else pg_catalog.quote_ident($1) operator(pg_catalog.||) '.'
        end operator(pg_catalog.||) pg_catalog.quote_ident($2::pg_catalog.text)
    )
    and pg_attribute.attnum operator(pg_catalog.>) 0
    and not pg_attribute.attisdropped
group by pg_class.oid
