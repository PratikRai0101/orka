create table if not exists orka.inbox_images (
  id uuid primary key,
  message_id uuid references orka.inbox_messages on delete cascade,
  reply_id uuid references orka.inbox_replies on delete cascade,
  position smallint not null check (position between 0 and 3),
  name text not null check (char_length(name) between 1 and 160),
  content_type text not null check (content_type in ('image/png','image/jpeg','image/gif','image/webp')),
  content bytea not null check (octet_length(content) between 1 and 786432),
  check ((message_id is null) <> (reply_id is null))
);

create unique index if not exists inbox_message_image_position
  on orka.inbox_images (message_id, position) where message_id is not null;
create unique index if not exists inbox_reply_image_position
  on orka.inbox_images (reply_id, position) where reply_id is not null;
