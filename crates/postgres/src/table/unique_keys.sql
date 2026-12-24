-- The columns of each index that allows no two equal rows, the primary key first.
-- `$1` is a schema or null, `$2` a table.
select array(
    select pg_attribute.attname::pg_catalog.text
    from pg_catalog.unnest(pg_index.indkey::pg_catalog.int2[])
        with ordinality as part (attnum, place)
    join pg_catalog.pg_attribute
        on pg_attribute.attrelid operator(pg_catalog.=) pg_index.indrelid
        and pg_attribute.attnum operator(pg_catalog.=) part.attnum
    -- The rest are only stored in the index.
    where part.place operator(pg_catalog.<=) pg_index.indnkeyatts
    order by part.place
) as columns, pg_index.indisprimary as is_primary
from pg_catalog.pg_index
where pg_index.indrelid operator(pg_catalog.=) pg_catalog.to_regclass(
        case when $1::pg_catalog.text is null then ''
            else pg_catalog.quote_ident($1) operator(pg_catalog.||) '.'
        end operator(pg_catalog.||) pg_catalog.quote_ident($2::pg_catalog.text)
    )
    and pg_index.indisunique
    and pg_index.indisvalid
    and pg_index.indpred is null
    and pg_index.indexprs is null
order by pg_index.indisprimary desc, pg_index.indexrelid
