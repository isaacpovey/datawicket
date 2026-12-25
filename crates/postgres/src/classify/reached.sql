-- Everything the server may run or read for each name: `$1` kinds, `$2` schemas and `$3` names.
-- A relation is the one the server would pick. Functions, operators and types are all those of
-- that name, because only the server knows which one fits.
-- It runs with the search path of whoever wrote the statement, so every function and operator
-- names its schema. Without that, a table owner could add an `=` that hides what they call.
-- Stored expressions are read as text, because the server has already resolved the names in them.
-- 16384 is the first oid that is not made by `initdb`. Compare the oid of the thing itself, and
-- not of what it calls: anyone can make an operator out of a built-in function.
--
-- What is reached is one of these:
--   relation, function
--   operator      the planner may use its commutator or negator instead
--   row_lock      a view that says `for update`
--   changing      a view that asks for something such as `current_user`, or for a random part
--   type          written in the statement, where any cast to it may be meant
--   coerced_type  a value becomes this type, by a function that is already known if there is one
--
-- `is_planned`: the planner may run it, which it does for a plain `explain` too. It computes
-- what is not volatile. To estimate, it also calls operators, volatile or not.
-- `is_sure`: false for what only has the right name, or is only called for some values. That
-- matters when it is volatile, but else it would be a warning on nearly every statement.
-- `may_differ`: asking again can give another answer, also when nobody changed any data. An author
-- can mark any function `immutable`, so only those of the server are believed.
with recursive asked as (
    select place, kind, asked.schema, asked.name::pg_catalog.name as name
    from rows from (
        pg_catalog.unnest($1::pg_catalog.text[]),
        pg_catalog.unnest($2::pg_catalog.text[]),
        pg_catalog.unnest($3::pg_catalog.text[])
    ) with ordinality as asked (kind, schema, name, place)
),
changed as (
    select place from asked where kind operator(pg_catalog.=) 'target'
),
candidate as (
    select
        asked.place,
        case
            when asked.kind operator(pg_catalog.=) 'field_of_value' then 'field'
            else asked.kind
        end as kind,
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
resolved_relation as (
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
-- Casts that apply by themselves, and those to `json`. Functions such as `row_to_json` look for
-- the latter while they run, and the planner calls those functions.
unwritten_cast as (
    select pg_cast.castsource as source, target.kind, target.oid, is_json
    from pg_catalog.pg_cast
    cross join lateral (values
        ('function', 'f', pg_cast.castfunc),
        ('coerced_type', 'i', pg_cast.casttarget)
    ) as target (kind, method, oid)
    cross join lateral (
        select pg_cast.casttarget operator(pg_catalog.=) any (array[114, 3802]::pg_catalog.oid[])
    ) as looked_for (is_json)
    where pg_cast.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
        and pg_cast.castmethod operator(pg_catalog.=) target.method::pg_catalog."char"
        and (pg_cast.castcontext operator(pg_catalog.<>) 'e' or is_json)
),
reached (place, kind, oid, is_planned, is_sure) as (
    (
        select place, 'relation', oid, false, true from resolved_relation
        union all
        select
            candidate.place,
            'function',
            pg_proc.oid,
            false,
            candidate.kind operator(pg_catalog.<>) 'field'
        from candidate
        join pg_catalog.pg_proc
            on pg_proc.proname operator(pg_catalog.=) candidate.name
            and pg_proc.pronamespace operator(pg_catalog.=) candidate.namespace
        where candidate.kind operator(pg_catalog.=) any (array['function', 'keyword_function'])
            -- `o.purge` calls `purge(o)` when `o` has no such column, whatever type `o` has.
            or candidate.kind operator(pg_catalog.=) 'field'
            and pg_proc.pronargs operator(pg_catalog.>=) 1
            and pg_proc.pronargs operator(pg_catalog.-) pg_proc.pronargdefaults operator(pg_catalog.<=) 1
        union all
        select candidate.place, 'operator', pg_operator.oid, false, false
        from candidate
        join pg_catalog.pg_operator
            on pg_operator.oprname operator(pg_catalog.=) candidate.name
            and pg_operator.oprnamespace operator(pg_catalog.=) candidate.namespace
        where candidate.kind operator(pg_catalog.=) 'operator'
            -- No operator made by `initdb` is volatile, or can get another commutator or negator.
            -- But `||` may use a cast.
            and (
                pg_operator.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
                or pg_operator.oprname operator(pg_catalog.=) '||'
            )
        union all
        -- These belong to no name. A value of one of the server's own types may be anywhere, and
        -- nothing says which types a function gets that turns any value into `json`.
        select null, kind, oid, is_json, false
        from unwritten_cast
        where is_json or source operator(pg_catalog.<) 16384::pg_catalog.oid
        union all
        -- Sorting, an index and the choice of a partition compare values with functions that no
        -- statement names. The planner does so too.
        select null, 'function', pg_proc.oid, true, false
        from (
            select amproc::pg_catalog.oid from pg_catalog.pg_amproc
            where oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            union all
            select pg_operator.oprcode::pg_catalog.oid
            from pg_catalog.pg_amop
            join pg_catalog.pg_operator on pg_operator.oid operator(pg_catalog.=) pg_amop.amopopr
            where pg_amop.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
                and pg_operator.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
        ) as compares (oid)
        join pg_catalog.pg_proc on pg_proc.oid operator(pg_catalog.=) compares.oid
        where (
                pg_proc.provolatile operator(pg_catalog.=) 'v'
                or pg_proc.prosqlbody is not null
                or pg_proc.oid operator(pg_catalog.<) 16384::pg_catalog.oid
            )
            -- Only C can have an argument of type `internal`. Extensions such as PostGIS have
            -- many of those that are volatile only because nobody marked them.
            and not 2281::pg_catalog.oid operator(pg_catalog.=) any (pg_proc.proargtypes::pg_catalog.oid[])
        union all
        -- `price(3)` is a cast when there is a type `price` and no such function. So is
        -- `o.price`, but that never calls the function of a cast.
        select
            candidate.place,
            case when candidate.kind operator(pg_catalog.=) 'field' then 'coerced_type' else 'type' end,
            pg_type.oid,
            false,
            false
        from candidate
        join pg_catalog.pg_type
            on pg_type.typname operator(pg_catalog.=) candidate.name
            and pg_type.typnamespace operator(pg_catalog.=) candidate.namespace
        where candidate.kind operator(pg_catalog.=) any (array['type', 'function', 'field'])
    )
    union
    select
        reached.place,
        next.kind,
        next.oid,
        reached.is_planned or next.is_planned,
        reached.is_sure and next.is_sure
    from reached
    cross join lateral (
        select
            node.kind,
            case
                when node.kind operator(pg_catalog.=) any (array['row_lock', 'changing']) then reached.oid
                else id::pg_catalog.oid
            end as oid,
            expression.is_planned,
            expression.is_sure
        from (
            select expression::pg_catalog.text, false, true, 'count'
            from pg_catalog.pg_rewrite
            cross join lateral (values (ev_action), (ev_qual)) as rule (expression)
            where reached.kind operator(pg_catalog.=) 'relation'
                and pg_rewrite.ev_class operator(pg_catalog.=) reached.oid
                -- The others are rules for a change.
                and (
                    pg_rewrite.ev_type operator(pg_catalog.=) '1'
                    or exists (select from changed where changed.place operator(pg_catalog.=) reached.place)
                )
                and pg_rewrite.ev_class operator(pg_catalog.>=) 16384::pg_catalog.oid
            union all
            select expression::pg_catalog.text, false, true, 'count'
            from pg_catalog.pg_policy
            cross join lateral (values (polqual), (polwithcheck)) as policy (expression)
            join pg_catalog.pg_class
                on pg_class.oid operator(pg_catalog.=) pg_policy.polrelid
                and pg_class.relrowsecurity
            where reached.kind operator(pg_catalog.=) 'relation'
                and pg_policy.polrelid operator(pg_catalog.=) reached.oid
            union all
            -- The body is only there for `begin atomic` and `return`, and not for a string.
            select expression::pg_catalog.text, is_planned, true, 'count'
            from pg_catalog.pg_proc
            cross join lateral (values
                (proargdefaults, false),
                (prosqlbody, provolatile operator(pg_catalog.<>) 'v')
            ) as function (expression, is_planned)
            where reached.kind operator(pg_catalog.=) 'function'
                and pg_proc.oid operator(pg_catalog.=) reached.oid
                and pg_proc.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            union all
            select pg_constraint.conbin::pg_catalog.text, true, true, 'count'
            from pg_catalog.pg_constraint
            where reached.kind operator(pg_catalog.=) any (array['type', 'coerced_type'])
                and pg_constraint.contypid operator(pg_catalog.=) reached.oid
            union all
            -- The default of a domain, for a column that gets no value.
            select typdefaultbin::pg_catalog.text, false, false, 'do_not_count'
            from pg_catalog.pg_type
            where reached.kind operator(pg_catalog.=) any (array['type', 'coerced_type'])
                and pg_type.oid operator(pg_catalog.=) reached.oid
                and typdefaultbin is not null
            union all
            -- The planner looks at all of these for a `select` too, and runs what is not volatile.
            select stored.expression::pg_catalog.text, false, false, stored.volatile_functions
            from (
                select conbin, 'count_for_a_change' from pg_catalog.pg_constraint
                where conrelid operator(pg_catalog.=) reached.oid
                union all
                select expression, 'count_for_a_change' from pg_catalog.pg_index
                cross join lateral (values (indexprs), (indpred)) as parts (expression)
                where indrelid operator(pg_catalog.=) reached.oid
                union all
                select partexprs, 'count_for_a_change' from pg_catalog.pg_partitioned_table
                where partrelid operator(pg_catalog.=) reached.oid
                union all
                select stxexprs, 'count_for_a_change' from pg_catalog.pg_statistic_ext
                where stxrelid operator(pg_catalog.=) reached.oid
                union all
                -- Nearly every table has a `nextval`.
                select adbin, 'do_not_count' from pg_catalog.pg_attrdef
                where adrelid operator(pg_catalog.=) reached.oid
            ) as stored (expression, volatile_functions)
            where reached.kind operator(pg_catalog.=) 'relation'
                and reached.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
                and stored.expression is not null
        ) as expression (tree, is_planned, is_sure, volatile_functions)
        -- No backslashes, because a session can change what they mean.
        cross join (values
            ('relation', ':relid ([0-9]+)'),
            ('function', ':(?:funcid|opfuncid|aggfnoid|winfnoid) ([0-9]+)'),
            ('operator', ':opno ([0-9]{5,})'),
            ('row_lock', ':hasForUpdate (true)'),
            ('changing', '[{](SQLVALUEFUNCTION|TABLESAMPLECLAUSE) '),
            -- Every type that is mentioned: of a constant, a cast, a row, or what a function
            -- returns. A short number is a basic type, or a kind such as `:jointype 1`.
            ('coerced_type', ':[a-z_]*(?:type|typeid|typeId|typid) ([0-9]{5,})'),
            -- `json_to_record(…) as (a price)`
            ('coerced_type', ':funccoltypes [(]o ([0-9 ]+)[)]'),
            -- `xmltable`. The end tells it from the columns of a `with` query.
            ('coerced_type', ':coltypes [(]o ([0-9 ]+)[)] :coltypmods [(][^)]*[)] :colcollations [(][^)]*[)] :colexprs')
        ) as node (kind, pattern)
        cross join lateral pg_catalog.regexp_matches(expression.tree, node.pattern, 'g') as found (match)
        cross join lateral pg_catalog.unnest(pg_catalog.string_to_array(found.match[1], ' ')) as id
        where expression.volatile_functions operator(pg_catalog.=) 'count'
            or not exists (
                select from pg_catalog.pg_proc
                where node.kind operator(pg_catalog.=) 'function'
                    and pg_proc.oid operator(pg_catalog.=) id::pg_catalog.oid
                    and pg_proc.provolatile operator(pg_catalog.=) 'v'
            )
            or expression.volatile_functions operator(pg_catalog.=) 'count_for_a_change'
            and exists (select from changed where changed.place operator(pg_catalog.=) reached.place)
        union all
        select 'relation', pg_inherits.inhrelid, false, true
        from pg_catalog.pg_inherits
        where reached.kind operator(pg_catalog.=) 'relation'
            and pg_inherits.inhparent operator(pg_catalog.=) reached.oid
        union all
        -- An aggregate is always marked immutable. What it calls says more.
        select 'function', called::pg_catalog.oid, false, true
        from pg_catalog.pg_aggregate
        cross join lateral pg_catalog.unnest(array[
            aggtransfn, aggfinalfn, aggcombinefn, aggserialfn,
            aggdeserialfn, aggmtransfn, aggminvtransfn, aggmfinalfn
        ]::pg_catalog.oid[]) as called
        where reached.kind operator(pg_catalog.=) 'function'
            and pg_aggregate.aggfnoid::pg_catalog.oid operator(pg_catalog.=) reached.oid
        union all
        -- It starts as text.
        select 'coerced_type', state, false, true
        from pg_catalog.pg_aggregate
        cross join lateral (values (aggtranstype), (aggmtranstype)) as states (state)
        where reached.kind operator(pg_catalog.=) 'function'
            and pg_aggregate.aggfnoid::pg_catalog.oid operator(pg_catalog.=) reached.oid
        union all
        -- An argument becomes the type that the function takes, without a cast in sight.
        select 'coerced_type', part, false, true
        from pg_catalog.pg_proc
        cross join lateral pg_catalog.unnest(
            coalesce(proallargtypes, proargtypes::pg_catalog.oid[]) operator(pg_catalog.||) prorettype
        ) as part
        where reached.kind operator(pg_catalog.=) 'function'
            and pg_proc.oid operator(pg_catalog.=) reached.oid
            and pg_proc.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
        union all
        select 'function', used.oprcode::pg_catalog.oid,
            written.oprrest::pg_catalog.oid operator(pg_catalog.<>) 0::pg_catalog.oid
            or written.oprjoin::pg_catalog.oid operator(pg_catalog.<>) 0::pg_catalog.oid, false
        from pg_catalog.pg_operator as written
        join pg_catalog.pg_operator as used on used.oid operator(pg_catalog.=) any (
            array[written.oid, written.oprcom, written.oprnegate]
        )
        where reached.kind operator(pg_catalog.=) 'operator'
            and written.oid operator(pg_catalog.=) reached.oid
        union all
        select reached.kind, part, false, true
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
        where reached.kind operator(pg_catalog.=) any (array['type', 'coerced_type'])
            and pg_type.oid operator(pg_catalog.=) reached.oid
        union all
        select 'function', called::pg_catalog.oid, true, false
        from pg_catalog.pg_range
        cross join lateral (values (rngsubdiff), (rngcanonical)) as functions (called)
        where reached.kind operator(pg_catalog.=) any (array['type', 'coerced_type'])
            and reached.oid operator(pg_catalog.=) any (array[rngtypid, rngmultitypid])
        union all
        -- It reads the `3` in `price(3)`, before anything is planned.
        select 'function', typmodin::pg_catalog.oid, true, false
        from pg_catalog.pg_type
        where reached.kind operator(pg_catalog.=) 'type'
            and pg_type.oid operator(pg_catalog.=) reached.oid
        union all
        -- Text next to a column becomes its type, and next to a whole row the types of all.
        select 'coerced_type', reltype, false, false
        from pg_catalog.pg_class
        where reached.kind operator(pg_catalog.=) 'relation'
            and reached.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            and pg_class.oid operator(pg_catalog.=) reached.oid
        union all
        -- What functions such as `array_agg`, `range_agg` and `unnest` make out of a value.
        select 'coerced_type', made, false, false
        from (
            select oid, typarray from pg_catalog.pg_type
            union all
            select rngtypid, rngmultitypid from pg_catalog.pg_range
            union all
            select rngmultitypid, rngtypid from pg_catalog.pg_range
        ) as related (source, made)
        where reached.kind operator(pg_catalog.=) any (array['type', 'coerced_type'])
            and reached.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            and related.source operator(pg_catalog.=) reached.oid
        union all
        -- The parser applies these, and it knows the type of every value.
        select unwritten_cast.kind, unwritten_cast.oid, false, false
        from unwritten_cast
        where reached.kind operator(pg_catalog.=) any (array['type', 'coerced_type'])
            and unwritten_cast.source operator(pg_catalog.=) reached.oid
            and unwritten_cast.source operator(pg_catalog.>=) 16384::pg_catalog.oid
            and not is_json
        union all
        select 'function', pg_cast.castfunc, false, true
        from pg_catalog.pg_type
        -- The name of `text[]` is `text`.
        join pg_catalog.pg_cast on pg_cast.casttarget operator(pg_catalog.=) any (
            array[pg_type.oid, pg_type.typarray]
        )
        where reached.kind operator(pg_catalog.=) 'type'
            and pg_type.oid operator(pg_catalog.=) reached.oid
            and pg_cast.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
        union all
        -- `quote_literal`, `quote_nullable` and `||` turn any value into text themselves, and
        -- the planner calls all three.
        select 'function', pg_cast.castfunc, true, false
        from pg_catalog.pg_cast
        where reached.kind operator(pg_catalog.=) 'function'
            and reached.oid operator(pg_catalog.=) any (array[1285, 1290, 2003, 2004]::pg_catalog.oid[])
            and pg_cast.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            and pg_cast.casttarget operator(pg_catalog.=) 25::pg_catalog.oid
    ) as next
    where next.oid operator(pg_catalog.<>) 0::pg_catalog.oid
)
select
    reached.place,
    case when label.counts then pg_proc.proname::pg_catalog.text end as function,
    pg_proc.proretset is true as returns_set,
    case
        when pg_proc.oid operator(pg_catalog.<) 16384::pg_catalog.oid then 'built_in'
        when pg_language.lanpltrusted then 'trusted_language'
        else 'untrusted_language'
    end as origin,
    pg_proc.provolatile operator(pg_catalog.=) 'v' as is_volatile,
    pg_namespace.nspname::pg_catalog.text as schema,
    pg_class.relname::pg_catalog.text as relation,
    pg_class.relkind::pg_catalog.text as relation_kind,
    resolved_relation.oid is not null as is_resolved,
    reached.is_planned,
    reached.kind operator(pg_catalog.=) 'row_lock' as locks_rows,
    (
        reached.kind operator(pg_catalog.=) 'function'
        and (reached.is_sure or calls_field.place is not null)
        and (
            pg_proc.oid operator(pg_catalog.>=) 16384::pg_catalog.oid
            or pg_proc.provolatile operator(pg_catalog.<>) 'i'
        )
        or reached.kind operator(pg_catalog.=) 'relation'
        and reached.is_sure
        and pg_class.oid operator(pg_catalog.<) 16384::pg_catalog.oid
        or reached.kind operator(pg_catalog.=) 'changing'
        and reached.is_sure
    ) as may_differ,
    pg_class.relrowsecurity as has_row_security,
    -- A view, and a table that others inherit from, pass the change on to other tables.
    pg_class.relkind operator(pg_catalog.=) 'v' or exists (
        select from pg_catalog.pg_inherits
        join pg_catalog.pg_class as child on child.oid operator(pg_catalog.=) pg_inherits.inhrelid
        where pg_inherits.inhparent operator(pg_catalog.=) pg_class.oid and not child.relispartition
    ) or exists (
        select from pg_catalog.pg_trigger
        where pg_trigger.tgrelid operator(pg_catalog.=) pg_class.oid
            and not pg_trigger.tgisinternal
            and pg_trigger.tgenabled operator(pg_catalog.<>) 'D'
    ) or exists (
        select from pg_catalog.pg_rewrite
        where pg_rewrite.ev_class operator(pg_catalog.=) pg_class.oid
            and pg_rewrite.ev_type operator(pg_catalog.<>) '1'
    ) as passes_changes_on,
    exists (
        select from pg_catalog.pg_constraint
        where pg_constraint.confrelid operator(pg_catalog.=) pg_class.oid
            and pg_constraint.confupdtype operator(pg_catalog.=) any (array['c', 'n', 'd']::pg_catalog."char"[])
    )
    -- Before Postgres 15, a row that moves to another partition counts as deleted.
    or (pg_class.relispartition or pg_class.relkind operator(pg_catalog.=) 'p') and exists (
        select from pg_catalog.pg_constraint
        where pg_constraint.confrelid operator(pg_catalog.=) pg_class.oid
            and pg_constraint.confdeltype operator(pg_catalog.=) any (array['c', 'n', 'd']::pg_catalog."char"[])
    ) as cascades_updates,
    exists (
        select from pg_catalog.pg_constraint
        where pg_constraint.confrelid operator(pg_catalog.=) pg_class.oid
            and pg_constraint.confdeltype operator(pg_catalog.=) any (array['c', 'n', 'd']::pg_catalog."char"[])
    ) as cascades_deletes
from reached
left join pg_catalog.pg_proc
    on reached.kind operator(pg_catalog.=) 'function'
    and pg_proc.oid operator(pg_catalog.=) reached.oid
left join pg_catalog.pg_language on pg_language.oid operator(pg_catalog.=) pg_proc.prolang
left join pg_catalog.pg_class
    on reached.kind operator(pg_catalog.=) 'relation'
    and pg_class.oid operator(pg_catalog.=) reached.oid
left join pg_catalog.pg_namespace on pg_namespace.oid operator(pg_catalog.=) pg_class.relnamespace
left join resolved_relation
    on resolved_relation.place operator(pg_catalog.=) reached.place
    and resolved_relation.oid operator(pg_catalog.=) pg_class.oid
-- `o.date` is a column when a table in the statement has one, and else it may call `date(o)`.
left join asked as calls_field
    on calls_field.place operator(pg_catalog.=) reached.place
    and (
        calls_field.kind operator(pg_catalog.=) 'field_of_value'
        or calls_field.kind operator(pg_catalog.=) 'field'
        and not exists (
            select from resolved_relation as read
            join pg_catalog.pg_attribute on pg_attribute.attrelid operator(pg_catalog.=) read.oid
            where pg_attribute.attname operator(pg_catalog.=) calls_field.name
        )
    )
cross join lateral (
    select reached.is_sure
        or pg_proc.oid is null
        or pg_proc.oid operator(pg_catalog.<) 16384::pg_catalog.oid
        or pg_proc.provolatile operator(pg_catalog.=) 'v' as counts
) as label
where label.counts or pg_proc.proretset
