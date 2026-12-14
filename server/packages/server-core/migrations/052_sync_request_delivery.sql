alter table orka.sync_requests add column if not exists last_delivered_at timestamptz;
