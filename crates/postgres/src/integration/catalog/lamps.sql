-- A column for each way of ordering that may go wrong, with ties and nulls
create extension citext;
create schema codes;
alter extension citext set schema codes;
create type size as enum ('small', 'large', 'huge');
create domain ratio as real;
create table lamps (
    id int primary key,
    total numeric, watts float8, ratio ratio, name text, german text collate "de-x-icu",
    size size, made date, seen timestamptz, tags text[], during int4range, code codes.citext,
    "x""; drop table lamps; --" char(3), lit boolean, took interval, address inet, bits bit varying,
    pair codes.citext[], ref uuid
);
insert into lamps select i,
    case when i % 5 <> 0 then (i % 4)::numeric / 3 end,
    case i % 6 when 0 then 'nan' when 1 then 'infinity' when 2 then '-infinity' when 3 then null else 1e-7 * i end,
    case when i % 7 <> 0 then 0.1 * (i % 5) end,
    case when i % 3 <> 0 then (array['', 'it''s', 'Zug', 'äpfel', 'a\b', E'new\nline', 'NULL'])[i % 7 + 1] end,
    (array['Zug', 'äpfel', 'apfel', 'Äpfel', 'zug', null])[i % 6 + 1],
    (array['small', 'large', 'huge', null])[i % 4 + 1]::size,
    case i % 5 when 0 then 'infinity' when 1 then '-infinity' when 2 then null else date '2026-01-01' + i end,
    case when i % 5 <> 0 then timestamptz '2026-01-01 00:00:00.000001+02' + i % 9 * interval '1 microsecond' end,
    case when i % 4 <> 0 then array[(i % 3)::text, null] end,
    case when i % 4 <> 0 then int4range(i % 5, 10, '[]') end,
    (array['a', 'B', 'A', 'b', null])[i % 5 + 1],
    case when i % 4 <> 0 then (i % 3)::text end,
    case when i % 3 <> 0 then i % 2 = 0 end,
    case when i % 5 <> 0 then i % 4 * interval '1 month 1 second' end,
    case when i % 5 <> 0 then inet '10.0.0.0/8' + i % 6 end,
    case when i % 5 <> 0 then (i % 6)::bit(4)::bit varying end,
    case when i % 5 <> 0 then array[(array['a', 'B', 'A'])[i % 3 + 1]::codes.citext] end,
    case when i % 5 <> 0 then md5((i % 6)::text)::uuid end
from generate_series(1, 60) as i;
analyze;
