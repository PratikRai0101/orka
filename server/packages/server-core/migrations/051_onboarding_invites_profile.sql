-- Who sent an invite, so a pending invite can name its sender.
alter table orka.invites add column if not exists invited_by uuid;

-- The agents a person says they use and the company they give during onboarding.
alter table orka.profiles add column if not exists agents text[];
alter table orka.profiles add column if not exists company text;
alter table orka.profiles drop constraint if exists profiles_agents_check;
alter table orka.profiles add constraint profiles_agents_check check (agents is null or cardinality(agents) <= 10);
alter table orka.profiles drop constraint if exists profiles_company_check;
alter table orka.profiles add constraint profiles_company_check check (company is null or char_length(company) <= 80);
