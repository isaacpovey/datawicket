create schema warehouse;
go
create table customers (id int identity constraint customers_pk primary key, name nvarchar(100) not null, email varchar(200) constraint customers_email unique);
create table orders (
    id int identity(1, 1) not null constraint orders_pk primary key,
    customer_id int not null constraint orders_customer references customers (id),
    status varchar(20) not null default 'open',
    total decimal(12, 2) constraint orders_total check (total >= 0),
    taxed as total * 1.25,
    note nvarchar(max)
);
create index orders_open on orders (total desc) include (note) where status = 'open';
create index orders_status on orders (status, customer_id);
alter index orders_status on orders disable;
insert into customers (name, email) values (N'Ada', 'ada@shop.example'), (N'Bo', 'bo@shop.example');
insert into orders (customer_id, total) values (1, 10), (1, 20), (2, 30);
exec sp_addextendedproperty 'MS_Description', 'What people bought', 'schema', 'dbo', 'table', 'orders';
exec sp_addextendedproperty 'MS_Description', 'Without tax', 'schema', 'dbo', 'table', 'orders', 'column', 'total';
go
create table warehouse.stock (item varchar(20) not null, place int not null, amount int, primary key (item, place desc));
go
create trigger warehouse.watch on warehouse.stock after update as return;
go
create view open_orders as select id, status from orders where status = 'open';
go
create function tax(@total decimal(12, 2)) returns decimal(12, 2) as begin return @total * 0.25 end;
go
create function lines(@id int) returns table as return select id, total from orders where id = @id;
go
create procedure archive @before datetime2, @count int output as set @count = 0;
