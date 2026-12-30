create table orders (id int primary key, customer_id int, status varchar(20), total decimal(12, 2), note nvarchar(max), details xml, place geography, [update] int, [delete] int);
create table customers (id int primary key, name nvarchar(100));
create table watched (id int primary key);
create table audit (id int);
create table accounts (id int primary key);
create table members (account_id int references accounts (id) on delete cascade);
create sequence order_ids as int start with 1;
create synonym bills for orders;
go
create trigger watch on watched after insert, update, delete as insert into audit select id from inserted;
go
create view open_orders as select * from orders where status = 'open';
go
create view hidden_view with encryption as select * from orders;
go
create function rate(@a int) returns int with execute as caller as begin return @a end;
go
create function tax(@a int) returns int as begin declare @b int; set @b = @a; return dbo.rate(@b) end;
go
create function evil() returns int as begin exec xp_x; return 1 end;
go
create function hidden_function() returns int with encryption as begin return 1 end;
go
create function lines(@a int) returns table as return select * from orders where id = @a;
go
create view latest as with a as (select o.*, 1 b from orders o), c as (select a.* from a) select c.id from c;
go
create function ranked(@a int) returns @b table (id int) as begin declare @c int = 1; with d as (select o.* from orders o) insert into @b select d.id from d; return end;
go
create view nested as select dbo.evil() a from open_orders;
go
create view product as select dbo.evil() a;
go
create function label(@a int) returns @b table (id int) as begin exec xp_x; return end;
go
create synonym traps for evil;
go
create synonym files for sys.dm_os_file_exists;
go
create function query() returns int as begin exec xp_x; return 1 end;
go
create view locking as select * from orders with (tablockx, holdlock);
go
create procedure archive as delete from orders where id < 0;
