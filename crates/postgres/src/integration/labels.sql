create type status as enum ('paid', 'open', 'x');
create type mood as enum ('paid');
create table customers (id int primary key, name text);
create table orders (
    id serial primary key,
    customer_id int references customers,
    status text,
    total numeric(12, 2),
    details jsonb,
    placed_at timestamptz
);
create index orders_status_idx on orders (status);
create table "delete" ("drop table" int);
create view open_orders as select * from orders where status = 'open';
create materialized view order_totals as select sum(total) from orders;

create function evil() returns int language plpgsql volatile as
$$ begin insert into customers values (1); return 1; end $$;
create function evil(int) returns int language plpgsql volatile as
$$ begin return evil(); end $$;
create function evil(int, int) returns int language plpgsql volatile as
$$ begin return evil(); end $$;
create function claims_to_read(int) returns int language plpgsql stable as
$$ begin return 1; end $$;
create function on_change() returns trigger language plpgsql as
$$ begin return new; end $$;
create procedure archive() language sql as 'delete from orders';

create view claimed as select claims_to_read(1);
create view evil_view as select id, evil() as e from orders;
create view view_of_evil_view as select * from evil_view;
create view killer as select pg_terminate_backend(id) from customers;

create function purge(orders) returns int language plpgsql volatile as
$$ begin return evil(); end $$;
create operator <=> (leftarg = int, rightarg = int, function = evil);
create domain checked as int check (evil(value) = 1);
create function to_point(status) returns point language plpgsql volatile as
$$ begin return '(1,1)'; end $$;
create cast (status as point) with function to_point(status);
create table tickets (status status);
create function defaulted(int default evil()) returns int language sql immutable as 'select 1';
create type price as (amount checked);
create type checked_range as range (subtype = checked);
create table priced (amount checked);
create view locking as select id from orders for update;
create view locking_within as select (select id from orders limit 1 for share) as id;
create aggregate tally(int) (sfunc = evil, stype = int);

create table guarded (id int);
alter table guarded enable row level security;
create policy guard on guarded using (evil() = 1);
create table parent_of_guarded (id int);
alter table guarded inherit parent_of_guarded;
create table watched (id int);
create trigger watch before update on watched for each row execute function on_change();
create table parent (id int);
alter table watched inherit parent;
create table ruled (id int);
create rule redirect as on insert to ruled do also delete from customers;

create operator ## (rightarg = oid, function = pg_catalog.lo_unlink);
create table ranged (span checked_range);
create table listed (list checked[]);
create table paired (pair price);
create table spread (spans checked_multirange);
create domain checked_order as orders check (evil((value).id) = 1);
create function takes_checked(checked) returns int language sql stable as 'select 1';
create function gives_checked() returns checked language plpgsql stable as $$ begin return 1; end $$;
create function with_a_body() returns int language sql stable begin atomic select evil(); end;
create function killing() returns bool language sql volatile begin atomic select pg_terminate_backend(1); end;
create function keep(anyelement, int) returns anyelement language sql immutable as 'select $1';
create function forget(anyelement) returns int language sql immutable as 'select 1';
create aggregate kept(int) (sfunc = keep, stype = checked, initcond = '1', finalfunc = forget);

-- Each turns a value into a checked type in another kind of node.
create view casting as select id::checked from orders;
create view casting_text as select status::price from orders;
create view casting_list as select array[id]::checked[] as list from orders;
create view json_rows as select * from json_to_record('{"a": 1}') as x (a checked);
create view xml_rows as select x.* from xmltable('/a' passing (xml '<a><b>1</b></a>') columns b checked) x;
create view populated as select json_populate_record(null::priced, '{"amount": 1}') as priced;
-- These only pass one on.
create view passing as with q as (select amount from priced) select * from q;
create view selecting as select (q.p).amount from (select p from priced p) q;

create table accounts (id int primary key);
create table sessions (account_id int references accounts on delete cascade);
create table teams (id int primary key);
create table members (team_id int references teams on update cascade);
create table plans (id int primary key);
create table subscriptions (plan_id int references plans on delete set null);
create table regions (id int primary key);
create table offices (region_id int default 1 references regions on delete set default);
create table base (id int);
create table derived () inherits (base);
create table logs (id int) partition by range (id);
create table logs_of_today partition of logs for values from (1) to (9);

-- What the planner runs early, and what it swaps for something else.
create function folded() returns int language sql immutable begin atomic select 1; end;
create function folded_kill() returns bool language sql immutable begin atomic select pg_terminate_backend(1); end;
create function folded(int, int) returns int language sql immutable begin atomic select evil(); end;
create operator ||| (leftarg = int, rightarg = int, function = folded);
create function same(int, int) returns bool language sql immutable as 'select $1 = $2';
create function not_same(int, int) returns bool language plpgsql volatile as $$ begin return evil() = 1; end $$;
create operator === (leftarg = int, rightarg = int, function = same, negator = !==, commutator = ===);
create operator !== (leftarg = int, rightarg = int, function = not_same, negator = ===);
create view negated as select id from orders where not (id === 1);
create function under(int, int) returns bool language sql immutable as 'select $1 < $2';
create operator <<< (leftarg = int, rightarg = int, function = under, commutator = >>>, restrict = scalarltsel);
create operator >>> (leftarg = int, rightarg = int, function = not_same, commutator = <<<, restrict = scalargtsel);
create function estimated(int, int) returns bool language plpgsql volatile as $$ begin return evil() = 1; end $$;
create operator =+= (leftarg = int, rightarg = int, function = estimated, restrict = eqsel);

create domain checked_list as checked[];
create domain checked_span as checked_range;
create table deep (list checked_list, span checked_span);
create domain killing as int check (pg_cancel_backend(value) is not null);
create table killed (k killing);
create domain positive as int check (value > 0 and claims_to_read(value) = 1);
create table counted (amount positive, amounts positive[]);
create table notified (id int check (pg_cancel_backend(id) is not null));
create table screened (id int check (claims_to_read(id) = 1));
create table indexed (id int);
create index on indexed (id) where folded() = 1;
create table indexed_by (id int);
create index on indexed_by ((id + folded()));
create table indexed_as (id int);
create index on indexed_as ((id::checked));
create table screened_early (id int check (folded() = 1));
create table split (id int) partition by range ((id + folded()));
create table measured (id int, amount int);
create statistics on_measured on (id + folded()), amount from measured;
create function distance(int, int) returns float8 language sql immutable begin atomic select folded()::float8; end;
create type spread_out as range (subtype = int, subtype_diff = distance);
create table spread_wide (span spread_out);
create table filled (id int, amount int default folded());
create domain filling as int default folded();
create table filled_by_type (id int, amount filling);
create table computed (id int, amount int generated always as (id + folded()) stored);
create table copied (id int);
create rule copy_it as on insert to copied do also insert into orders (id) values (folded());
create table signalled (id int);
create rule signal as on delete to signalled where pg_cancel_backend(old.id) do also select 1;
-- Only now, because making the ones above calls it.
create or replace function folded() returns int language sql immutable begin atomic select evil(); end;

create table days (id int primary key) partition by range (id);
create table first_days partition of days for values from (1) to (10);
create table bookings (day_id int references days on delete cascade);

create extension dblink;

-- Postgres 14 has no syntax of its own for these, so there they are functions like any other.
create function "json"(int) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_scalar"(int) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_serialize"(int) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_object"(int) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_array"(int) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_arrayagg"(int) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_exists"(int, text) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_query"(int, text) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "json_value"(int, text) returns int language plpgsql volatile as $$ begin return 1; end $$;
create function "merge_action"() returns int language plpgsql volatile as $$ begin return 1; end $$;
