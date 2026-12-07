alter table orka.inbox_messages
  add column if not exists source_agent text check (source_agent in ('claude', 'codex'));

alter table orka.inbox_replies
  add column if not exists source_agent text check (source_agent in ('claude', 'codex'));
