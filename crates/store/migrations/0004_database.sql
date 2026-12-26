-- Where a script started out. Null when that is not known, and on engines without a choice.
alter table history add column database text;
alter table saved_queries add column database text;
