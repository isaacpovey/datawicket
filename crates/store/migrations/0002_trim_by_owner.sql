alter table history add column may_have_changed integer not null default 0;

-- With the sizes in the index, trimming does not read the sources.
create index history_by_owner
    on history (agent_id, may_have_changed, id, octet_length(source));

-- What nobody answered is trimmed apart from what the person did.
create index approvals_by_agent
    on approvals (agent_id, decision in ('denied', 'expired'), decided_at, id,
        octet_length(source) + octet_length(reason));
