-- Ordinary project pulls only need to look up retained rows from an older server.
create index if not exists unscored_memory_holds on orka.review_requests(project_id,id)
where payload->>'decisionKind'='memory_conflict'
  and payload->>'status' in ('pending','stale','held')
  and not (payload ? 'evidenceScore');

-- A same-byte source publication must match its original authenticated input.
create index if not exists memory_receipt_revision on orka.receipts(project_id,author,(payload->'event'->>'revision'))
where payload->'event'->'resource'->>'kind'='memory' and not (payload ? 'memoryDecision');
