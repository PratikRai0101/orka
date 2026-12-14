#!/usr/bin/env bash
# Turns Hosted MCP access on for projects created before new projects had it
# on. Run it once, after deploying the API release that turns access on for
# new projects.
#
#   scripts/enable-hosted-mcp-for-existing-projects.sh [--dry-run] [psql arguments]
#
# The psql arguments choose the database, such as "$DATABASE_URL". PSQL
# replaces the psql command, for example to use the Compose database:
#   PSQL="docker compose exec -T db psql -U postgres -d orka"
#
# Only projects without a Hosted MCP setting are turned on, so running it again
# changes nothing. Projects whose Owner turned access off stay off and are
# listed. Projects in ORKA_HOSTED_MCP_PROJECT_IDS are already on through that
# setting and are left alone. Set it to the API's value, or to an empty value
# when the API has none; the script refuses to run while it is unset.
set -euo pipefail

if [ -z "${ORKA_HOSTED_MCP_PROJECT_IDS+x}" ]; then
  echo "Set ORKA_HOSTED_MCP_PROJECT_IDS to the API's value first, or to an empty value if the API has none." >&2
  echo "Projects in that list already have Hosted MCP access through it. Turning them on here as well would end that access for their existing connections until they connect again." >&2
  exit 2
fi

finish=commit
heading="Turned on Hosted MCP access for these projects:"
if [ "${1:-}" = "--dry-run" ]; then
  finish=rollback
  heading="Would turn on Hosted MCP access for these projects:"
  shift
fi
read -r -a psql <<<"${PSQL:-psql}"
"${psql[@]}" -X -q -v ON_ERROR_STOP=1 -v finish="$finish" -v heading="$heading" \
  -v configured="$ORKA_HOSTED_MCP_PROJECT_IDS" "$@" <<'SQL'
begin;
\echo :heading
insert into orka.hosted_mcp_project_access(project_id, enabled, changed_at)
select p.id, true, clock_timestamp()
from orka.projects p
where not exists (select 1 from orka.hosted_mcp_project_access h where h.project_id = p.id)
  and p.id <> all (array(select btrim(id)::uuid from unnest(string_to_array(:'configured', ',')) id where btrim(id) <> ''))
order by p.id
on conflict (project_id) do nothing
returning project_id;
\echo 'Left off because their Owner turned Hosted MCP access off:'
select project_id from orka.hosted_mcp_project_access where not enabled order by project_id;
:finish;
SQL
