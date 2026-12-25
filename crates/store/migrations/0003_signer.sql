-- Only shown to the person. The identity decides who an agent is.
alter table agents add column signer text;
