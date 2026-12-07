-- Retain the compact JSON text and number spellings. JSONB validates values
-- and provides structural equality when the sender retries a request.
alter table orka.inbox_messages
  add column if not exists author_label text check (char_length(author_label) between 1 and 120),
  add column if not exists metadata json not null default '{}'::json
    check (octet_length(metadata::text) <= 8192 and jsonb_typeof(metadata::jsonb) = 'object');
