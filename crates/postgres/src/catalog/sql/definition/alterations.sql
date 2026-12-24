-- $1 table or materialized view. What cannot be said while creating it, in the order it must run
with target as (
    select c.oid, pg_catalog.format('%I.%I', n.nspname, c.relname) as name, c.relkind, c.relispartition, c.relpartbound
    from pg_catalog.pg_class c
    join pg_catalog.pg_namespace n on n.oid = c.relnamespace
    where c.oid = $1
),
columns as (
    select a.*, pg_catalog.format(
        'ALTER %s %s ALTER COLUMN %I ',
        case when target.relkind = 'm' then 'MATERIALIZED VIEW' else 'TABLE' end, target.name, a.attname
    ) as prefix
    from pg_catalog.pg_attribute a
    join target on target.oid = a.attrelid
    where a.attnum > 0::int2 and not a.attisdropped
),
steps (step, position, source) as (
    select 1, a.attnum::text, a.prefix || 'SET STORAGE ' || case a.attstorage
        when 'p' then 'PLAIN' when 'e' then 'EXTERNAL' when 'x' then 'EXTENDED' when 'm' then 'MAIN'
    end
    from columns a
    join pg_catalog.pg_type t on t.oid = a.atttypid
    where a.attstorage <> t.typstorage
    union all
    select 1, attnum::text, pg_catalog.format('%sSET STATISTICS %s', prefix, attstattarget)
    from columns
    where attstattarget >= 0
    union all
    -- Servers also keep a pg_attver here, which nobody can set
    select 1, attnum::text, pg_catalog.format('%sSET (%I = %L)', prefix, option_name, option_value)
    from columns
    cross join pg_catalog.pg_options_to_table(attoptions)
    where option_name = any ('{n_distinct,n_distinct_inherited}'::text[])
    union all
    -- An inherited column may have a default of its own
    select 1, a.attnum::text, pg_catalog.format('%sSET DEFAULT %s', a.prefix, pg_catalog.pg_get_expr(d.adbin, d.adrelid))
    from columns a
    join target on not target.relispartition
    join pg_catalog.pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
    where not a.attislocal and a.attgenerated = ''
    union all
    select 2, s.relname::text, pg_catalog.format(
        'ALTER SEQUENCE %I.%I OWNED BY %s.%I', n.nspname, s.relname, target.name, a.attname
    )
    from target
    join pg_catalog.pg_depend d on d.refobjid = target.oid
    join pg_catalog.pg_class s on s.oid = d.objid and s.relkind = 'S'
    join pg_catalog.pg_namespace n on n.oid = s.relnamespace
    join columns a on a.attnum::int4 = d.refobjsubid
    where d.classid = 'pg_catalog.pg_class'::regclass::oid
        and d.refclassid = 'pg_catalog.pg_class'::regclass::oid
        and d.deptype = 'a'
    union all
    select 3, con.conname::text, pg_catalog.format(
        'ALTER TABLE %s ADD CONSTRAINT %I %s', target.name, con.conname, pg_catalog.pg_get_constraintdef(con.oid)
    )
    from target
    join pg_catalog.pg_constraint con on con.conrelid = target.oid
    where con.contype = any ('{c,n}'::"char"[]) and not con.convalidated and (con.conislocal or target.relispartition)
    union all
    select 4, c.relname::text, pg_catalog.pg_get_indexdef(i.indexrelid)
    from pg_catalog.pg_index i
    join pg_catalog.pg_class c on c.oid = i.indexrelid
    where i.indrelid = $1 and not exists (
        select from pg_catalog.pg_constraint
        where conindid = i.indexrelid and conrelid = $1 and contype = any ('{p,u,x}'::"char"[])
    )
    union all
    select 5, c.relname::text, pg_catalog.format('ALTER INDEX %I.%I SET (%s)', n.nspname, c.relname, (
        select pg_catalog.string_agg(pg_catalog.format('%I = %L', option_name, option_value), ', ')
        from pg_catalog.pg_options_to_table(c.reloptions)
    ))
    from pg_catalog.pg_constraint con
    join pg_catalog.pg_class c on c.oid = con.conindid
    join pg_catalog.pg_namespace n on n.oid = c.relnamespace
    where con.conrelid = $1 and con.contype = any ('{p,u,x}'::"char"[]) and c.reloptions is not null
    union all
    select 6, con.conname::text, pg_catalog.format(
        'ALTER TABLE %s ADD CONSTRAINT %I %s', target.name, con.conname, pg_catalog.pg_get_constraintdef(con.oid)
    )
    from target
    join pg_catalog.pg_constraint con on con.conrelid = target.oid
    where con.contype = 'f' and con.conparentid = 0::oid
    union all
    select 7, '', pg_catalog.format(
        'ALTER TABLE %I.%I ATTACH PARTITION %s %s',
        n.nspname, parent.relname, target.name, pg_catalog.pg_get_expr(target.relpartbound, target.oid)
    )
    from target
    join pg_catalog.pg_inherits i on i.inhrelid = target.oid
    join pg_catalog.pg_class parent on parent.oid = i.inhparent
    join pg_catalog.pg_namespace n on n.oid = parent.relnamespace
    where target.relispartition
)
select source from steps order by step, position
