create schema billing;
create schema "Odd ""Names"".";

create type billing.order_status as enum ('open', 'it''s paid', 'back\slash');
create domain billing.percentage as numeric(5,2) not null check (value between 0 and 100);

create sequence billing.invoice_numbers;
create function billing.next_reference() returns text language sql volatile as
$$ select 'INV-' || nextval('billing.invoice_numbers') $$;

-- The same name as public.orders
create table billing.orders (
    id serial primary key,
    reference text not null default billing.next_reference(),
    status billing.order_status not null default 'it''s paid',
    discount billing.percentage default 0,
    net numeric(12,2) not null,
    tax numeric(12,2) not null default 0,
    gross numeric(12,2) generated always as (net + tax) stored,
    label varchar(20) collate "C",
    notes text,
    constraint "net, or nothing" check (net >= 0)
) with (fillfactor = 70, autovacuum_enabled = false);
alter table billing.orders alter column notes set storage external;
alter table billing.orders alter column notes set statistics 500;
alter table billing.orders alter column label set (n_distinct = 5);
alter table billing.orders add constraint old_rows check (tax < 1000) not valid;
alter index billing.orders_pkey set (fillfactor = 80);
create unique index orders_reference_key on billing.orders (lower(reference)) include (net) where net > 0;
comment on table billing.orders is E'What we billed\n-- and it''s a \\ comment';
comment on column billing.orders.net is 'Before tax';
comment on constraint "net, or nothing" on billing.orders is 'No credit notes';
comment on index billing.orders_reference_key is 'Case does not matter';

create table "Odd ""Names""."."Order Lines" (
    "Order Id" bigint generated always as identity (start with 1000 increment by 10 cache 5 cycle),
    "line.no" int not null,
    "x""; drop table orders; --" text default '"; drop table orders; --',
    "größe" real,
    primary key ("Order Id", "line.no")
);
create table "Odd ""Names""."."x""; drop table orders; --" (
    id uuid primary key default gen_random_uuid(),
    parent_order bigint,
    parent_line int,
    constraint "to the ""lines""" foreign key (parent_order, parent_line)
        references "Odd ""Names""."."Order Lines" ("Order Id", "line.no")
        match full on update cascade on delete set null deferrable initially deferred
);
create table "Odd ""Names""."."a23456789012345678901234567890123456789012345678901234567890123" (
    "b23456789012345678901234567890123456789012345678901234567890123" int primary key
);

create table visits (
    store_id bigint not null references stores,
    visited_at timestamptz not null,
    visitor text,
    primary key (store_id, visited_at)
) partition by range (visited_at);
create table visits_2025 partition of visits for values from ('2025-01-01') to ('2026-01-01');
create table visits_2026 partition of visits for values from ('2026-01-01') to ('2027-01-01');
create index visits_visitor_idx on visits (visitor);

create table bookings (
    room int not null,
    during tstzrange not null,
    exclude using gist (during with &&) where (room = 1)
);
create table people (name text not null, born date);
create table staff (hired date not null default current_date, manager text) inherits (people);
create unlogged table sessions (id int, started timestamptz);
create table nothing ();

create view paid_orders with (security_barrier) as
    select id, total, status from orders where status = 'paid';
create view "Paid Orders" as
    select p.id as "Order Id", p.total * 2 as twice, 'back\slash'::text as text from paid_orders p;
comment on view paid_orders is 'Paid';
create materialized view orders_by_day as
    select placed_at::date as day, count(*) as orders from orders group by 1;
create unique index orders_by_day_key on orders_by_day (day);

create function order_total(orders) returns numeric language sql stable as $$ select $1.total $$;
create function order_total(id bigint, "with Tax" boolean default true) returns numeric language plpgsql stable as
$_$ begin return (select total from public.orders o where o.id = $1); end $_$;
comment on function order_total(bigint, boolean) is 'By id';
create procedure settle(id bigint) language sql as $$ update orders set status = 'settled' where orders.id = $1 $$;
create aggregate longest(text) (sfunc = pg_catalog.textcat, stype = text);

create function stamp() returns trigger language plpgsql as $$ begin return new; end $$;
create trigger stamp_people before insert on people for each row execute function stamp();
alter table people enable row level security;
create policy adults on people using (born < '2008-01-01');
analyze;
