create table if not exists orka.product_feedback (
  id uuid primary key,
  user_id uuid not null,
  request_id uuid,
  client text not null check (char_length(client) between 1 and 100),
  category text not null check (category in ('bug', 'missing_feature', 'blocker', 'other')),
  tool text check (char_length(tool) between 1 and 100),
  text text not null check (char_length(text) between 1 and 8000),
  context text check (char_length(context) between 1 and 2000),
  created_at timestamptz not null default clock_timestamp(),
  reviewed_at timestamptz,
  reviewed_by uuid,
  check ((reviewed_at is null) = (reviewed_by is null)),
  unique (user_id, request_id)
);

create index if not exists product_feedback_queue
  on orka.product_feedback ((reviewed_at is not null), created_at desc, id desc);
