-- Everything the server would run or read for each name: `$1` kinds, `$2` schemas, `$3` names.
-- It runs with the search path of whoever wrote the statement, so every function and operator
-- names its schema. Without that, a table owner could add an `=` that hides what they call.
-- Stored expressions are read as text, because the server has already resolved the names in them.
-- 16384 is the first oid that is not made by `initdb`.
with recursive asked as (
    select place, kind, asked.schema, asked.name::pg_catalog.name as name
    from rows from (
        pg_catalog.unnest($1::pg_catalog.text[]),
        pg_catalog.unnest($2::pg_catalog.text[]),
        pg_catalog.unnest($3::pg_catalog.text[])
    ) with ordinality as asked (kind, schema, name, place)
),
candidate as (
    select
        asked.place,
        asked.kind,
        asked.name,
        pg_namespace.oid as namespace,
        pg_catalog.array_position(pg_catalog.current_schemas(true), pg_namespace.nspname) as rank
    from asked
    join pg_catalog.pg_namespace on case
        when asked.schema is null
            then pg_namespace.nspname operator(pg_catalog.=) any (pg_catalog.current_schemas(true))
        when asked.schema operator(pg_catalog.=) 'pg_temp'
            then pg_namespace.oid operator(pg_catalog.=) pg_catalog.pg_my_temp_schema()
        else pg_namespace.nspname::pg_catalog.text operator(pg_catalog.=) asked.schema
    end
),
named_relation as (
    select distinct on (candidate.place)
        candidate.place,
        coalesce(pg_index.indrelid, pg_class.oid) as oid
    from candidate
    join pg_catalog.pg_class
        on pg_class.relname operator(pg_catalog.=) candidate.name
        and pg_class.relnamespace operator(pg_catalog.=) candidate.namespace
    left join pg_catalog.pg_index on pg_index.indexrelid operator(pg_catalog.=) pg_class.oid
    where candidate.kind operator(pg_catalog.=) any (array['relation', 'shadowed', 'target', 'object'])
    order by candidate.place, candidate.rank
),
reached (place, kind, oid) as (
    (
        select place, 'relation', oid from named_relation
        union all
        select candidate.place, 'function', pg_proc.oid
        from candidate
        join pg_catalog.pg_proc
            on pg_proc.proname operator(pg_catalog.=) candidate.name
            and pg_proc.pronamespace operator(pg_catalog.=) candidate.namespace
        left join pg_catalog.pg_type on pg_type.oid operator(pg_catalog.=) pg_proc.proargtypes[0]
        where candidate.kind operator(pg_catalog.=) any (array['function', 'keyword_function'])
            -- `o.purge` calls `purge(o)` when `o` has no such column.
            or candidate.kind operator(pg_catalog.=) 'field'
            and pg_type.typtype operator(pg_catalog.=) any (array['c', 'd', 'p']::pg_catalog."char"[])
            and pg_proc.pronargs operator(pg_catalog.-) pg_proc.pronargdefaults operator(pg_catalog.<=) 1
        union all
        select candidate.place, 'function', pg_operator.oprcode::pg_catalog.oid
        from candidate
        join pg_catalog.pg_operator
            on pg_operator.oprname operator(pg_catalog.=) candidate.name
            and pg_operator.oprnamespace operator(pg_catalog.=) candidate.namespace
        where candidate.kind operator(pg_catalog.=) 'operator'
            -- No operator made by `initdb` is volatile.
            and pg_operator.oprcode::pg_catalog.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
        union all
        -- A cast that applies by itself may be anywhere, so it belongs to no name.
        select null, 'function', pg_cast.castfunc
        from pg_catalog.pg_cast
        where pg_cast.castcontext operator(pg_catalog.<>) 'e'
            and pg_cast.castfunc operator(pg_catalog.>=) 16384::pg_catalog.oid
        union all
        -- `price(3)` is a cast when there is a type `price` and no such function.
        select candidate.place, 'type', pg_type.oid
        from candidate
        join pg_catalog.pg_type
            on pg_type.typname operator(pg_catalog.=) candidate.name
            and pg_type.typnamespace operator(pg_catalog.=) candidate.namespace
        where candidate.kind operator(pg_catalog.=) any (array['type', 'function'])
    )
    union
    select reached.place, next.kind, next.oid
    from reached
    cross join lateral (
        select
            case
                when stored.match[3] is not null then 'row_lock'
                when stored.match[1] operator(pg_catalog.=) 'relid' then 'relation'
                else 'function'
            end as kind,
            coalesce(stored.match[2]::pg_catalog.oid, reached.oid) as oid
        from (
            select pg_rewrite.ev_action::pg_catalog.text
            from pg_catalog.pg_rewrite
            where reached.kind operator(pg_catalog.=) 'relation'
                and pg_rewrite.ev_class operator(pg_catalog.=) reached.oid
                and pg_rewrite.ev_type operator(pg_catalog.=) '1'
                and pg_rewrite.ev_class operator(pg_catalog.>=) 16384::pg_catalog.oid
            union all
            select expression::pg_catalog.text
            from pg_catalog.pg_policy
            cross join lateral (values (polqual), (polwithcheck)) as policy (expression)
            join pg_catalog.pg_class
                on pg_class.oid operator(pg_catalog.=) pg_policy.polrelid
                and pg_class.relrowsecurity
            where reached.kind operator(pg_catalog.=) 'relation'
                and pg_policy.polrelid operator(pg_catalog.=) reached.oid
            union all
            select pg_proc.proargdefaults::pg_catalog.text
            from pg_catalog.pg_proc
            where reached.kind operator(pg_catalog.=) 'function'
                and pg_proc.oid operator(pg_catalog.=) reached.oid
            union all
            select pg_constraint.conbin::pg_catalog.text
            from pg_catalog.pg_constraint
            where reached.kind operator(pg_catalog.=) 'type'
                and pg_constraint.contypid operator(pg_catalog.=) reached.oid
        ) as expression (tree)
        cross join lateral pg_catalog.regexp_matches(
            expression.tree, ':(relid|funcid|opfuncid|aggfnoid|winfnoid) ([0-9]+)|:(hasForUpdate) true', 'g'
        ) as stored (match)
        union all
        select 'relation', pg_inherits.inhrelid
        from pg_catalog.pg_inherits
        where reached.kind operator(pg_catalog.=) 'relation'
            and pg_inherits.inhparent operator(pg_catalog.=) reached.oid
        union all
        -- An aggregate is always marked immutable. What it calls says more.
        select 'function', called::pg_catalog.oid
        from pg_catalog.pg_aggregate
        cross join lateral pg_catalog.unnest(array[
            aggtransfn, aggfinalfn, aggcombinefn, aggserialfn,
            aggdeserialfn, aggmtransfn, aggminvtransfn, aggmfinalfn
        ]::pg_catalog.oid[]) as called
        where reached.kind operator(pg_catalog.=) 'function'
            and pg_aggregate.aggfnoid::pg_catalog.oid operator(pg_catalog.=) reached.oid
        union all
        select 'type', part
        from pg_catalog.pg_type
        cross join lateral (
            values (typbasetype), (typelem)
            union all
            select atttypid from pg_catalog.pg_attribute
            where attrelid operator(pg_catalog.=) typrelid and attnum operator(pg_catalog.>) 0
            union all
            select rngsubtype from pg_catalog.pg_range
            where pg_type.oid operator(pg_catalog.=) any (array[rngtypid, rngmultitypid])
        ) as parts (part)
        where reached.kind operator(pg_catalog.=) 'type'
            and pg_type.oid operator(pg_catalog.=) reached.oid
        union all
        -- These turn text into rows of the type of their argument, which can be a table's.
        select 'type', pg_class.reltype
        from pg_catalog.pg_class
        where reached.kind operator(pg_catalog.=) 'relation'
            and pg_class.oid operator(pg_catalog.=) reached.oid
            and exists (
                select from asked
                where asked.name operator(pg_catalog.~) '^jsonb?_populate_record'
            )
        union all
        select 'function', pg_cast.castfunc
        from pg_catalog.pg_cast
        where reached.kind operator(pg_catalog.=) 'type'
            and pg_cast.castfunc operator(pg_catalog.>=) 16384::pg_catalog.oid
            and (
                pg_cast.casttarget operator(pg_catalog.=) reached.oid
                or pg_cast.castsource operator(pg_catalog.=) reached.oid
                and reached.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            )
    ) as next
    where next.oid operator(pg_catalog.<>) 0::pg_catalog.oid
)
select
    reached.place,
    pg_proc.proname::pg_catalog.text as function,
    case
        when pg_proc.oid operator(pg_catalog.<) 16384::pg_catalog.oid then 'built_in'
        when pg_language.lanpltrusted then 'trusted_language'
        else 'untrusted_language'
    end as origin,
    pg_proc.provolatile operator(pg_catalog.=) 'v' as is_volatile,
    pg_namespace.nspname::pg_catalog.text as schema,
    pg_class.relname::pg_catalog.text as relation,
    pg_class.relkind::pg_catalog.text as relation_kind,
    named_relation.oid is not null as is_named,
    reached.kind operator(pg_catalog.=) 'row_lock' as locks_rows,
    exists (
        select from pg_catalog.pg_trigger
        where pg_trigger.tgrelid operator(pg_catalog.=) pg_class.oid
            and not pg_trigger.tgisinternal
            and pg_trigger.tgenabled operator(pg_catalog.<>) 'D'
    ) or exists (
        select from pg_catalog.pg_rewrite
        where pg_rewrite.ev_class operator(pg_catalog.=) pg_class.oid
            and pg_rewrite.ev_type operator(pg_catalog.<>) '1'
    ) as reacts_to_changes
from reached
left join pg_catalog.pg_proc
    on reached.kind operator(pg_catalog.=) 'function'
    and pg_proc.oid operator(pg_catalog.=) reached.oid
left join pg_catalog.pg_language on pg_language.oid operator(pg_catalog.=) pg_proc.prolang
left join pg_catalog.pg_class
    on reached.kind operator(pg_catalog.=) 'relation'
    and pg_class.oid operator(pg_catalog.=) reached.oid
left join pg_catalog.pg_namespace on pg_namespace.oid operator(pg_catalog.=) pg_class.relnamespace
left join named_relation
    on named_relation.place operator(pg_catalog.=) reached.place
    and named_relation.oid operator(pg_catalog.=) pg_class.oid
