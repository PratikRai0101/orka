alter table orka.inbox_messages
  add column if not exists source_agent_identity text check (
    source_agent_identity is null or (source_agent is null and source_agent_identity collate "C" ~ '^[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?$')
  ),
  add column if not exists source_agent_from_connection boolean not null default false,
  drop constraint if exists inbox_messages_agent_connection_check,
  add constraint inbox_messages_agent_connection_check check (
    not source_agent_from_connection or coalesce(source_agent, source_agent_identity) is not null
  );

alter table orka.inbox_replies
  add column if not exists source_agent_identity text check (
    source_agent_identity is null or (source_agent is null and source_agent_identity collate "C" ~ '^[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?$')
  ),
  add column if not exists source_agent_from_connection boolean not null default false,
  drop constraint if exists inbox_replies_agent_connection_check,
  add constraint inbox_replies_agent_connection_check check (
    not source_agent_from_connection or coalesce(source_agent, source_agent_identity) is not null
  );
