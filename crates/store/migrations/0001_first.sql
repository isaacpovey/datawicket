create table folders (
    id text primary key,
    parent_id text references folders (id),
    name text not null,
    position integer not null
) strict;

create table connections (
    id text primary key,
    folder_id text references folders (id),
    position integer not null,
    name text not null,
    engine text not null,
    environment text not null,
    spec text not null,
    seal blob not null
) strict;

create table access_levels (
    connection_id text primary key references connections (id) on delete cascade,
    read text not null,
    change text not null,
    high text not null,
    seal blob not null
) strict;

create table agents (
    id text primary key,
    name text not null,
    identity text not null,
    created_at integer not null,
    last_used_at integer not null,
    blocked integer not null,
    seal blob not null
) strict;

create table agent_connections (
    agent_id text not null references agents (id) on delete cascade,
    connection_id text not null references connections (id) on delete cascade,
    primary key (agent_id, connection_id)
) strict;

create table temporary_grants (
    agent_id text not null references agents (id) on delete cascade,
    connection_id text not null references connections (id) on delete cascade,
    up_to text not null,
    until integer not null,
    seal blob not null,
    primary key (agent_id, connection_id)
) strict;

-- No foreign keys here or in approvals. The record must outlive the connection and the agent,
-- and a null agent means the user ran it.
create table history (
    id integer primary key,
    connection_id text not null,
    agent_id text,
    source text not null,
    started_at integer not null,
    took_ms integer not null,
    rows integer not null,
    outcome text not null
) strict;

create table approvals (
    id text primary key,
    agent_id text not null,
    connection_id text not null,
    source text not null,
    reason text not null,
    risk text not null,
    asked_at integer not null,
    decided_at integer not null,
    decision text not null
) strict;

create index approvals_by_decided_at on approvals (decided_at, id);

create table saved_queries (
    id text primary key,
    connection_id text references connections (id) on delete set null,
    name text not null,
    source text not null,
    updated_at integer not null
) strict;

create table tabs (
    id text primary key,
    position integer not null,
    connection_id text references connections (id) on delete set null,
    kind text not null,
    text text not null,
    state text not null
) strict;

create table catalogs (
    connection_id text primary key references connections (id) on delete cascade,
    objects text not null,
    fetched_at integer not null
) strict;

create table settings (
    key text primary key,
    value text not null
) strict;
