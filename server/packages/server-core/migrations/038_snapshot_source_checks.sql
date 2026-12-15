-- The API accepts OpenCode and Antigravity next to Pi. Both columns kept the
-- earlier list under the name PostgreSQL gave their inline check.
alter table orka.handoffs
  drop constraint handoffs_source_check,
  add constraint handoffs_source_check
    check (source in ('claude', 'codex', 'pi', 'opencode', 'antigravity'));

alter table orka.team_session_blob_intents
  drop constraint team_session_blob_intents_provider_check,
  add constraint team_session_blob_intents_provider_check
    check (provider in ('codex', 'claude', 'pi', 'opencode', 'antigravity'));
