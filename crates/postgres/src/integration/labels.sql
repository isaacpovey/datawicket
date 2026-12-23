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
