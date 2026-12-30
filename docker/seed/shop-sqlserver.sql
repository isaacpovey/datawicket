set nocount on;
set xact_abort on;
go
if db_id('shop_unfinished') is not null drop database shop_unfinished;
create database shop_unfinished;
go
alter database shop_unfinished set recovery simple;
if suser_id('shop') is null create login shop with password = 'shop', check_policy = off;
go
use shop_unfinished;
go
create user shop for login shop;
alter role db_owner add member shop;
go

create table customers (
    id bigint identity primary key,
    email nvarchar(200) not null unique,
    name nvarchar(100) not null,
    country nchar(2) not null,
    created_at datetimeoffset(0) not null default sysdatetimeoffset()
);

create table stores (
    id bigint identity primary key,
    name nvarchar(100) not null,
    region varchar(40) not null
);

create table products (
    id bigint identity primary key,
    sku varchar(40) not null unique,
    name nvarchar(100) not null,
    price decimal(12, 2) not null check (price > 0),
    active bit not null default 1
);

create table orders (
    id bigint identity primary key,
    customer_id bigint not null references customers,
    store_id bigint not null references stores,
    status varchar(20) not null default 'pending'
        check (status in ('pending', 'paid', 'shipped', 'settled', 'refunded', 'cancelled')),
    total decimal(12, 2) not null default 0 check (total >= 0),
    currency char(3) not null default 'EUR',
    metadata nvarchar(max) not null default '{}' check (isjson(metadata) = 1),
    note nvarchar(max),
    placed_at datetimeoffset(0) not null default sysdatetimeoffset(),
    settled_at datetimeoffset(0),
    row_version rowversion
);

create table line_items (
    id bigint identity primary key,
    order_id bigint not null references orders on delete cascade,
    product_id bigint not null references products,
    quantity int not null check (quantity > 0),
    unit_price decimal(12, 2) not null
);

create index orders_customer on orders (customer_id);
create index orders_placed on orders (placed_at desc) include (status, total);
create index line_items_order on line_items (order_id);
go

create view open_orders as
    with waiting as (
        select o.* from orders o where o.status in ('pending', 'paid')
    )
    select w.id, c.name customer, w.status, w.total, w.placed_at
    from waiting w
    join customers c on c.id = w.customer_id;
go

create function orders_of(@customer bigint) returns table as return
    select id, status, total, placed_at from orders where customer_id = @customer;
go

create procedure archive_orders @before datetimeoffset as
    delete from orders where placed_at < @before and status = 'cancelled';
go

insert into customers (email, name, country, created_at)
select concat('customer', value, '@example.com'),
    concat(choose(1 + value % 8, 'Ada', 'Björn', 'Chloé', 'Dmitri', 'Eszter', 'Femi', 'Grace', 'Hiro'),
        ' ', choose(1 + value / 8 % 7, 'Lovelace', 'Nilsson', 'Durand', 'Ivanov', 'Nagy', 'Okafor', 'Sato')),
    choose(1 + value % 5, 'GB', 'SE', 'FR', 'DE', 'JP'),
    dateadd(hour, -value * 7, sysdatetimeoffset())
from generate_series(1, 500);

insert into stores (name, region)
values ('Amsterdam', 'eu-west'), ('Stockholm', 'eu-north'), ('London', 'uk'), ('Tokyo', 'asia');

insert into products (sku, name, price, active)
select concat('SKU-', format(value, '0000')),
    concat(choose(1 + value % 5, 'Oak', 'Linen', 'Steel', 'Paper', 'Wool'), ' ',
        choose(1 + value / 5 % 4, 'lamp', 'chair', 'notebook', 'blanket')),
    5 + value * 3 % 200 + 0.99, iif(value % 11 = 0, 0, 1)
from generate_series(1, 60);

insert into orders (customer_id, store_id, status, total, metadata, note, placed_at, settled_at)
select 1 + value * 37 % 500, 1 + value % 4, picked.status, 10 + value * 17 % 900 + 0.50,
    concat('{"channel": "', iif(value % 3 = 0, 'app', 'web'), '", "items": ', 1 + value % 3, '}'),
    iif(value % 9 = 0, 'Leave it with the neighbours', null),
    dateadd(minute, -value * 13, sysdatetimeoffset()),
    iif(picked.status = 'settled', dateadd(minute, 60 - value * 13, sysdatetimeoffset()), null)
from generate_series(1, 20000)
cross apply (
    select choose(1 + value % 7, 'settled', 'paid', 'shipped', 'settled', 'pending', 'cancelled', 'refunded') status
) picked;

insert into line_items (order_id, product_id, quantity, unit_price)
select o.id, p.id, 1 + (o.id + item.value) % 4, p.price
from orders o
cross apply generate_series(1, 1 + cast(o.id % 3 as int)) item
join products p on p.id = 1 + (o.id * 7 + item.value * 13) % 60;
go

use master;
go
alter database shop_unfinished modify name = shop;
go
