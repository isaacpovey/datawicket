insert into "Odd ""Names""."."Order Lines" ("Order Id", "line.no") overriding system value
    select 1 + i / 3, i % 3 from generate_series(0, 29) as i;
insert into visits
    select 1 + i % 5, timestamptz '2025-12-20' + i * interval '1 day' from generate_series(1, 30) as i;
insert into people select 'person ' || i from generate_series(1, 30) as i;
insert into staff (name) select 'staff ' || i from generate_series(1, 30) as i;
insert into sessions select generate_series(1, 30);

create table keyed_people (id int primary key);
create table keyed_staff () inherits (keyed_people);
insert into keyed_people select generate_series(1, 30);
insert into keyed_staff select generate_series(1, 30);

-- None of these unique indexes tells all rows apart at every moment
create table nearly_keyed (id int unique, part int not null, late int not null unique deferrable initially deferred);
create unique index on nearly_keyed (part) where part > 100;
create unique index on nearly_keyed (part, lower(late::text));
insert into nearly_keyed select null, 1, i from generate_series(1, 30) as i;

create extension file_fdw;
create server files foreign data wrapper file_fdw;
create foreign table numbers (id int) server files options (program 'seq 1 30');
