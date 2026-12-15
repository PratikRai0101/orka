#!/usr/bin/env bash
# Linux lifecycle test: real filesystem/locking, simulated Docker and ingress.
set -euo pipefail
workspace=$(mktemp -d)
trap 'rm -rf -- "$workspace"' EXIT
mkdir "$workspace/bin" "$workspace/stage"
export PATH="$workspace/bin:$PATH"
export TEST_COMMIT
TEST_COMMIT=$(printf 'a%.0s' {1..40})
image="ghcr.io/whysosaket/orka-api@sha256:$(printf 'b%.0s' {1..64})"
cat > "$workspace/bin/mountpoint" <<'STUB'
#!/usr/bin/env bash
[[ ${TEST_FAILURE:-} != mount ]]
STUB
cat > "$workspace/bin/curl" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
state="$TEST_LOG.state"
case "${!#}" in
  https://api.example.test/v2/instance)
    candidate=$(sed -n '1s/^# orka-api-upstream: //p' "$state/route")
    body='{'
    if [[ ${TEST_FAILURE:-} != team-compact && $(cat "$state/$candidate.compact") = true ]]; then
      body+='"teamCompactSessions":1,'
    fi
    if [[ ${TEST_FAILURE:-} != cli-login && $(cat "$state/$candidate.cli") = true ]]; then
      body+='"cliLogin":1,'
      package=$(cat "$state/$candidate.thencee")
      if [[ -n "$package" && ${TEST_FAILURE:-} != thencee-package ]]; then
        body+='"hostedMcpServer":{"cliLogin":true,"thenceePackage":"'"$package"'"},'
      fi
    fi
    # The failure offers signed blob links exactly when the key is missing.
    blob_links=$(cat "$state/$candidate.blob" 2>/dev/null || echo false)
    if [[ ${TEST_FAILURE:-} = blob-links ]]; then
      if [[ $blob_links = true ]]; then blob_links=false; else blob_links=true; fi
    fi
    if [[ $blob_links = true ]]; then
      body+='"blobLinks":1,'
    fi
    printf '%s}' "${body%,}"
    ;;
  https://mcp.example.test/.well-known/oauth-protected-resource/mcp)
    [[ ${TEST_FAILURE:-} != mcp-dns ]]
    printf '%s' '{"resource":"https://mcp.example.test/mcp","authorization_servers":["https://api.example.test/hosted-mcp"]}'
    ;;
  https://mcp.example.test/mcp)
    [[ ${TEST_FAILURE:-} != mcp-dns ]]
    [[ ${TEST_FAILURE:-} != mcp-challenge ]] || exit 0
    printf 'HTTP/2 401\r\nWWW-Authenticate: Bearer resource_metadata="https://mcp.example.test/.well-known/oauth-protected-resource/mcp"\r\n'
    printf 'Content-Type: application/json\r\n'
    if [[ ${TEST_FAILURE:-} = mcp-duplicate-content-type ]]; then
      printf 'content-type: application/json\r\n'
    fi
    printf '\r\n'
    ;;
  *) exit 1 ;;
esac
STUB
cat > "$workspace/bin/docker" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$TEST_LOG"
printf '%s\n' "$DOCKER_CONFIG" > "$TEST_LOG.credentials"
state="$TEST_LOG.state"
failure=${TEST_FAILURE:-}
record_route() {
  if grep -qxF '# orka-retention-maintenance: true' "$1"; then
    printf '# orka-retention-maintenance: true\n' > "$state/route"
  else
    sed -n '/^# orka-.*-upstream: /p' "$1" > "$state/route"
  fi
}
case "$*" in
  'login '*) [[ $(cat) = fixture-token ]] ;;
  'image inspect '*)
    if [[ "$failure" = revision ]]; then echo wrong; else echo "$TEST_COMMIT"; fi ;;
  'pull '*|'run '*check-deployment*|'run '*check-data-root*) ;;
  'compose config --quiet')
    [[ "$COMPOSE_PROJECT_NAME" = orka-managed && -f "$COMPOSE_ENV_FILES" ]]
    [[ "$COMPOSE_FILE" = *'/deploy/cloud/rollout.yml' && -d "$ORKA_ROUTES_DIR" ]]
    [[ "$failure" != config ]] ;;
  'compose config --environment')
    printf 'CADDY_CONFIG=%s\nDOMAIN=api.example.test\n' "${TEST_CADDY_CONFIG:-Caddyfile}"
    sed -nE '/^ORKA_(HOSTED_MCP_.*|TEAM_COMPACT_SESSIONS|BLOB_LINK_KEY)=/p' "$COMPOSE_ENV_FILES" ;;
  'container inspect '*) [[ -f "$state/${!#}" ]] ;;
  'inspect '*'Health.Status}} '*) printf 'healthy\n' ;;
  'inspect '*'State.Running}} '*)
    if [[ -f "$state/${!#}.stopped" ]]; then echo false; else echo true; fi ;;
  'inspect '*orka-managed-api-*)
    [[ -f "$state/${!#}" ]]
    if [[ "$failure" = candidate ]]; then echo 'exited unhealthy'; else echo 'running healthy'; fi ;;
  'inspect '*orka-managed-hosted-mcp-*)
    [[ -f "$state/${!#}" ]]
    if [[ "$failure" = mcp-readiness ]]; then echo 'exited unhealthy'; else echo 'running healthy'; fi ;;
  'ps -aq '*)
    if [[ "$failure" = foreign ]]; then echo foreign-container; fi ;;
  *'check-empty-database /run/data/postgres') [[ "$failure" != existing-data ]] ;;
  'compose ps -q auth') printf 'auth-container\n' ;;
  'compose up '*' db auth') touch "$state/db" "$state/auth" ;;
  'compose up '*' caddy')
    [[ -f "$ORKA_ROUTES_DIR/Caddyfile" ]]
    [[ "$failure" != install ]]
    touch "$state/caddy"
    record_route "$ORKA_ROUTES_DIR/Caddyfile" ;;
  'compose up '*' health-monitor') [[ "$failure" != monitor ]] ;;
  'compose exec -T caddy test -r '*) [[ -f "$state/caddy" ]] ;;
  'compose exec -T caddy caddy reload '*)
    case "$*" in
      *Candidatefile*)
        [[ "$failure" != reload ]]
        candidate=$(sed -n '1s/^# orka-api-upstream: //p' "$ORKA_ROUTES_DIR/Candidatefile")
        [[ -f "$state/$candidate.restart" ]]
        mcp_candidate=$(sed -n '2s/^# orka-hosted-mcp-upstream: //p' "$ORKA_ROUTES_DIR/Candidatefile")
        [[ -z "$mcp_candidate" || -f "$state/$mcp_candidate.restart" ]]
        record_route "$ORKA_ROUTES_DIR/Candidatefile" ;;
      *Maintenancefile*) record_route "$ORKA_ROUTES_DIR/Maintenancefile" ;;
      *) record_route "$ORKA_ROUTES_DIR/Caddyfile" ;;
    esac ;;
  'compose run '*' api orka-server migrate') [[ "$failure" != migrate ]] ;;
  'compose run -d '*)
    [[ "$*" = *'--no-deps'* && "$*" != *'--use-aliases'* ]]
    [[ "$4" = -T ]]
    for ((i=1; i<=$#; i++)); do
      if [[ ${!i} = --name ]]; then
        name=$((i+1))
        [[ ! -e "$state/${!name}" ]]
        touch "$state/${!name}"
        if [[ ${!name} = orka-managed-api-* ]]; then
          [[ "$*" =~ ORKA_TEAM_COMPACT_SESSIONS=(true|false) ]]
          printf '%s' "${BASH_REMATCH[1]}" > "$state/${!name}.compact"
          # Compose passes the CLI sign-in and Skills extension settings, and
          # the blob link key, from the deployment's env file.
          sed -n 's/^ORKA_HOSTED_MCP_CLI_LOGIN=//p' "$COMPOSE_ENV_FILES" > "$state/${!name}.cli"
          sed -n 's/^ORKA_THENCEE_PACKAGE=//p' "$COMPOSE_ENV_FILES" > "$state/${!name}.thencee"
          sed -n 's/^ORKA_HOSTED_MCP_SKILLS_EXTENSION=//p' "$COMPOSE_ENV_FILES" > "$state/${!name}.skills"
          if grep -Eq '^ORKA_BLOB_LINK_KEY=.' "$COMPOSE_ENV_FILES"; then echo true; else echo false; fi > "$state/${!name}.blob"
        fi
      fi
    done ;;
  'update --restart unless-stopped '*)
    [[ -f "$state/${!#}" && "$failure" != restart-policy ]]
    touch "$state/${!#}.restart" ;;
  'exec '*orka-server' verify-candidate') [[ "$failure" != capabilities ]] ;;
  'exec orka-managed-api-'*' sh -c '*ORKA_HOSTED_MCP_PROJECT_IDS*)
    printf '%s' '12345678-0000-4000-8000-000000000000' ;;
  'compose exec -T db psql -U postgres -d orka '*)
    [[ -f "$COMPOSE_ENV_FILES" && "$*" == *'configured=12345678-0000-4000-8000-000000000000'* ]]
    grep -q 'insert into orka.hosted_mcp_project_access' ;;
  'exec '*orka-managed-hosted-mcp-*' healthcheck') [[ "$failure" != mcp-bridge ]] ;;
  'stop --time 45 '*)
    ! grep -Eq "^# orka-(api|hosted-mcp)-upstream: ${!#}$" "$state/route"
    touch "$state/${!#}.stopped" ;;
  'rm '*)
    ! grep -Eq "^# orka-(api|hosted-mcp)-upstream: ${!#}$" "$state/route"
    rm -f -- "$state/${!#}" "$state/${!#}.restart" "$state/${!#}.stopped" ;;
  *'verify-deployment /run/orka.env') [[ "$failure" != public ]] ;;
  *) printf 'Unexpected Docker command: %s\n' "$*" >&2; exit 91 ;;
esac
STUB
chmod +x "$workspace/bin/"*
tar -cf "$workspace/stage/deploy.tar" deploy/ec2 deploy/cloud scripts/enable-hosted-mcp-for-existing-projects.sh
cp scripts/managed/deploy-routing.sh "$workspace/stage/"

new_root() {
  root="$workspace/$1"
  mkdir "$root" "$root/events.state"
  touch "$root/.env"
  chmod 600 "$root/.env"
  export TEST_LOG="$root/events"
}
deploy() {
  : > "$TEST_LOG"
  printf fixture-token | bash scripts/managed/deploy-managed.sh "$root" "$workspace/stage" "$image" "$TEST_COMMIT" fixture-user "${1:-false}" "${2:-unchanged}" "${3:-unchanged}" "${4:-unchanged}" "${5:-unchanged}" "${6:-unchanged}" "${7:-false}" "${8:-false}" "${9:-}" > "$root/output" 2>&1
}
require_failure() {
  if TEST_FAILURE="$1" deploy; then
    printf 'Expected deployment failure: %s\n' "$1" >&2
    exit 1
  fi
}
check_route() {
  [[ $(head -n 1 "$root/routes/Caddyfile") = "# orka-api-upstream: orka-managed-api-$1" ]]
  cmp -s <(sed -n '/^# orka-.*-upstream: /p' "$root/routes/Caddyfile") "$TEST_LOG.state/route"
}
check_no_backup_or_infra_restart() {
  if grep -E '/backups|pg_dump|compose stop|compose up .* (db auth|caddy)$' "$TEST_LOG"; then exit 1; fi
}
check_credentials_removed() {
  [[ ! -e $(cat "$TEST_LOG.credentials") ]]
  if grep -q fixture-token "$root/output"; then exit 1; fi
}

new_root fresh
deploy
check_route blue
[[ ! -e "$root/backups" && ! -e "$root/routes/bootstrap" ]]
[[ $(readlink "$root/active") = "$(readlink "$root/current")" ]]
check_credentials_removed
initial=$(readlink "$root/current")

mkdir "$root/backups"
touch "$root/backups/previous-archive"
deploy
check_route green
check_no_backup_or_infra_restart
[[ $(readlink "$root/current") != "$initial" && -f "$root/backups/previous-archive" ]]
[[ -f "$TEST_LOG.state/orka-managed-api-blue" ]]
check_credentials_removed
previous=$(readlink "$root/current")

for failure in revision config migrate candidate capabilities restart-policy monitor reload public; do
  require_failure "$failure"
  check_route green
  check_no_backup_or_infra_restart
  [[ $(readlink "$root/current") = "$previous" ]]
  [[ -f "$TEST_LOG.state/orka-managed-api-green" && -f "$root/backups/previous-archive" ]]
  check_credentials_removed
done
# A disconnected deploy may leave a transient in-memory route. Reconcile the
# saved route before recycling a slot, and alternate after successful releases.
echo '# orka-api-upstream: orka-managed-api-blue' > "$TEST_LOG.state/route"
deploy
check_route blue
check_no_backup_or_infra_restart
[[ $(readlink "$root/current") != "$previous" ]]

for failure in mount foreign existing-data; do
  new_root "$failure"
  require_failure "$failure"
  [[ ! -e "$root/active" && ! -e "$root/current" && ! -e "$root/routes/Caddyfile" ]]
  check_no_backup_or_infra_restart
done

new_root legacy
touch "$TEST_LOG.state/orka-managed-api-1"
if deploy; then echo 'Expected explicit ingress initialization' >&2; exit 1; fi
[[ ! -e "$root/routes/Caddyfile" && ! -e "$root/current" ]]
check_no_backup_or_infra_restart
if TEST_FAILURE=public deploy true; then echo 'Expected a failed legacy cutover' >&2; exit 1; fi
check_route 1
[[ -f "$TEST_LOG.state/orka-managed-api-1" && ! -e "$root/current" ]]
deploy true
check_route blue
[[ ! -e "$TEST_LOG.state/orka-managed-api-1" ]]
check_no_backup_or_infra_restart

new_root bootstrap-retry
require_failure install
[[ -f "$root/routes/bootstrap" && ! -e "$root/current" ]]
deploy
check_route green
[[ ! -e "$root/routes/bootstrap" ]]

new_root stable-ip
TEST_CADDY_CONFIG=Caddyfile.ip deploy
check_route blue
grep -q 'default_sni' "$root/routes/Caddyfile"
grep -q 'profile shortlived' "$root/routes/Caddyfile"
grep -q 'reverse_proxy orka-managed-api-blue:8080' "$root/routes/Caddyfile"

new_root permissions
chmod 644 "$root/.env"
if deploy; then echo 'Expected private env check to fail' >&2; exit 1; fi
[[ ! -s "$TEST_LOG" ]]
new_root hosted-mcp
printf 'UNCHANGED_FIXTURE=yes\n' >> "$root/.env"
printf '%s' 'https://claude.ai/api/mcp/auth_callback' > "$workspace/stage/hosted-mcp-callbacks"
deploy
if TEST_FAILURE=public deploy false enable; then exit 1; fi
check_route blue
[[ $(cat "$root/.env") = UNCHANGED_FIXTURE=yes ]]
deploy false enable
check_route green
grep -Fxq 'ORKA_HOSTED_MCP_ENABLED=true' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_REDIRECT_URIS=https://claude.ai/api/mcp/auth_callback' "$root/.env"
grep -Fxq 'UNCHANGED_FIXTURE=yes' "$root/.env"
[[ $(stat -c %a "$root/.env") = 600 ]]
deploy false disable
check_route blue
grep -Fxq 'ORKA_HOSTED_MCP_ENABLED=false' "$root/.env"
if grep -q 'ORKA_HOSTED_MCP_REDIRECT_URIS' "$root/.env"; then exit 1; fi
if compgen -G "$root/.env.hosted-mcp.*" >/dev/null; then exit 1; fi

new_root compact-team-sessions
printf 'UNCHANGED_FIXTURE=yes\n' >> "$root/.env"
deploy
check_route blue
# An unset setting means on, and the public check confirms it.
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=true api' "$TEST_LOG"
if TEST_FAILURE=team-compact deploy; then exit 1; fi
check_route blue
if TEST_FAILURE=team-compact deploy false unchanged unchanged enable; then exit 1; fi
check_route blue
[[ $(cat "$root/.env") = UNCHANGED_FIXTURE=yes ]]
deploy false unchanged unchanged enable
check_route green
grep -Fxq 'ORKA_TEAM_COMPACT_SESSIONS=true' "$root/.env"
grep -Fxq 'UNCHANGED_FIXTURE=yes' "$root/.env"
[[ $(stat -c %a "$root/.env") = 600 ]]
deploy
check_route blue
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=true api' "$TEST_LOG"
deploy false unchanged unchanged disable
check_route green
grep -Fxq 'ORKA_TEAM_COMPACT_SESSIONS=false' "$root/.env"
if compgen -G "$root/.env.hosted-mcp.*" >/dev/null; then exit 1; fi
# Off stays off on later deployments, without the capability.
TEST_FAILURE=team-compact deploy
check_route blue
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=false api' "$TEST_LOG"
# As in the API, false, 0, off and no, in any case, turn it off, and every
# other value, or none, leaves it on.
printf 'UNCHANGED_FIXTURE=yes\nORKA_TEAM_COMPACT_SESSIONS=\n' > "$root/.env"
deploy
check_route green
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=true api' "$TEST_LOG"
printf 'UNCHANGED_FIXTURE=yes\nORKA_TEAM_COMPACT_SESSIONS=Off\n' > "$root/.env"
deploy
check_route blue
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=false api' "$TEST_LOG"
printf 'UNCHANGED_FIXTURE=yes\nORKA_TEAM_COMPACT_SESSIONS=0\n' > "$root/.env"
deploy
check_route green
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=false api' "$TEST_LOG"
printf 'UNCHANGED_FIXTURE=yes\nORKA_TEAM_COMPACT_SESSIONS=NO\n' > "$root/.env"
deploy
check_route blue
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=false api' "$TEST_LOG"
printf 'UNCHANGED_FIXTURE=yes\nORKA_TEAM_COMPACT_SESSIONS=yes\n' > "$root/.env"
deploy
check_route green
grep -Fq -- '-e ORKA_TEAM_COMPACT_SESSIONS=true api' "$TEST_LOG"

new_root cli-login
printf 'UNCHANGED_FIXTURE=yes\nORKA_HOSTED_MCP_ENABLED=true\n' >> "$root/.env"
deploy
check_route blue
if TEST_FAILURE=cli-login deploy false unchanged unchanged unchanged enable; then exit 1; fi
check_route blue
[[ $(cat "$root/.env") = $'UNCHANGED_FIXTURE=yes\nORKA_HOSTED_MCP_ENABLED=true' ]]
deploy false unchanged unchanged unchanged enable
check_route green
grep -Fxq 'ORKA_HOSTED_MCP_CLI_LOGIN=true' "$root/.env"
grep -Fxq 'UNCHANGED_FIXTURE=yes' "$root/.env"
[[ $(stat -c %a "$root/.env") = 600 ]]
if TEST_FAILURE=thencee-package deploy false unchanged unchanged unchanged enable unchanged false false 0.1.0; then exit 1; fi
check_route green
! grep -q '^ORKA_THENCEE_PACKAGE=' "$root/.env"
deploy false unchanged unchanged unchanged enable unchanged false false 0.1.0
check_route blue
grep -Fxq 'ORKA_THENCEE_PACKAGE=thencee@0.1.0' "$root/.env"
if deploy false unchanged unchanged unchanged disable unchanged false false 0.1.0; then exit 1; fi
[[ ! -s "$TEST_LOG" ]]
if deploy false unchanged unchanged unchanged enable unchanged false false 00.1.0; then exit 1; fi
[[ ! -s "$TEST_LOG" ]]
deploy
check_route green
grep -Fxq 'ORKA_HOSTED_MCP_CLI_LOGIN=true' "$root/.env"
grep -Fxq 'ORKA_THENCEE_PACKAGE=thencee@0.1.0' "$root/.env"
if deploy false disable unchanged unchanged enable; then echo 'Expected thencee sign-in to require Hosted MCP'; exit 1; fi
[[ ! -s "$TEST_LOG" ]]
deploy false disable
check_route blue
grep -Fxq 'ORKA_HOSTED_MCP_ENABLED=false' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_CLI_LOGIN=false' "$root/.env"
! grep -q '^ORKA_THENCEE_PACKAGE=' "$root/.env"
if compgen -G "$root/.env.hosted-mcp.*" >/dev/null; then exit 1; fi

new_root skills-extension
printf 'UNCHANGED_FIXTURE=yes\nORKA_HOSTED_MCP_ENABLED=true\n' >> "$root/.env"
deploy
check_route blue
if TEST_FAILURE=public deploy false unchanged unchanged unchanged unchanged enable; then exit 1; fi
check_route blue
[[ $(cat "$root/.env") = $'UNCHANGED_FIXTURE=yes\nORKA_HOSTED_MCP_ENABLED=true' ]]
deploy false unchanged unchanged unchanged unchanged enable
check_route green
[[ $(cat "$TEST_LOG.state/orka-managed-api-green.skills") = true ]]
grep -Fxq 'ORKA_HOSTED_MCP_SKILLS_EXTENSION=true' "$root/.env"
grep -Fxq 'UNCHANGED_FIXTURE=yes' "$root/.env"
[[ $(stat -c %a "$root/.env") = 600 ]]
deploy
check_route blue
[[ $(cat "$TEST_LOG.state/orka-managed-api-blue.skills") = true ]]
deploy false unchanged unchanged unchanged unchanged disable
check_route green
[[ $(cat "$TEST_LOG.state/orka-managed-api-green.skills") = false ]]
grep -Fxq 'ORKA_HOSTED_MCP_SKILLS_EXTENSION=false' "$root/.env"
if deploy false disable unchanged unchanged unchanged enable; then echo 'Expected the Skills extension to require Hosted MCP'; exit 1; fi
[[ ! -s "$TEST_LOG" ]]
deploy false unchanged unchanged unchanged unchanged enable
deploy false disable
grep -Fxq 'ORKA_HOSTED_MCP_ENABLED=false' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_SKILLS_EXTENSION=false' "$root/.env"
if grep -Fxq 'ORKA_HOSTED_MCP_SKILLS_EXTENSION=true' "$root/.env"; then exit 1; fi
if compgen -G "$root/.env.hosted-mcp.*" >/dev/null; then exit 1; fi

new_root blob-links
deploy
check_route blue
# The public API must offer signed blob links exactly when the key is set.
if TEST_FAILURE=blob-links deploy; then echo 'Expected links without a key to fail'; exit 1; fi
check_route blue
link_key=$(printf 'c%.0s' {1..64})
printf 'ORKA_BLOB_LINK_KEY=%s\n' "$link_key" >> "$root/.env"
if TEST_FAILURE=blob-links deploy; then echo 'Expected a key without links to fail'; exit 1; fi
check_route blue
deploy
check_route green
if grep -Fq "$link_key" "$root/output" "$TEST_LOG"; then echo 'The key was logged'; exit 1; fi

new_root standalone-mcp
printf '%s' 'https://mcp.example.test/mcp' > "$workspace/stage/hosted-mcp-public-url"
deploy
if deploy false unchanged stage; then echo 'Expected Hosted MCP to require enablement'; exit 1; fi
if TEST_FAILURE=mcp-bridge deploy false enable stage; then exit 1; fi
check_route blue
[[ ! -s "$root/.env" ]]
deploy false enable stage
check_route green
grep -Fxq 'mcp.example.test {' "$root/routes/Caddyfile"
grep -Fxq '# orka-hosted-mcp-upstream: orka-managed-hosted-mcp-blue' "$root/routes/Caddyfile"
grep -Fxq 'ORKA_HOSTED_MCP_PUBLIC_URL=https://mcp.example.test/mcp' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_PREFER_STANDALONE=false' "$root/.env"
grep -Eq '^ORKA_HOSTED_MCP_GATEWAY_KEY=[0-9a-f]{64}$' "$root/.env"
key_before=$(sed -n '/^ORKA_HOSTED_MCP_GATEWAY_KEY=/p' "$root/.env")
for failure in mcp-readiness mcp-bridge mcp-dns mcp-challenge mcp-duplicate-content-type; do
  if TEST_FAILURE="$failure" deploy false unchanged prefer; then exit 1; fi
  check_route green
  grep -Fxq 'ORKA_HOSTED_MCP_PREFER_STANDALONE=false' "$root/.env"
  [[ -f "$TEST_LOG.state/orka-managed-hosted-mcp-blue" ]]
done
deploy false unchanged prefer
check_route blue
grep -Fxq '# orka-hosted-mcp-upstream: orka-managed-hosted-mcp-green' "$root/routes/Caddyfile"
grep -Fxq 'ORKA_HOSTED_MCP_PREFER_STANDALONE=true' "$root/.env"
test "$key_before" = "$(sed -n '/^ORKA_HOSTED_MCP_GATEWAY_KEY=/p' "$root/.env")"
deploy
check_route green
grep -Fxq '# orka-hosted-mcp-upstream: orka-managed-hosted-mcp-blue' "$root/routes/Caddyfile"
deploy false unchanged disable
check_route blue
grep -Fxq 'ORKA_HOSTED_MCP_ENABLED=true' "$root/.env"
if grep -Eq 'ORKA_HOSTED_MCP_(GATEWAY_KEY|PUBLIC_URL|PREFER_STANDALONE)' "$root/.env"; then exit 1; fi
if grep -Fq 'mcp.example.test' "$root/routes/Caddyfile"; then exit 1; fi
[[ ! -f "$TEST_LOG.state/orka-managed-hosted-mcp-blue" && ! -f "$TEST_LOG.state/orka-managed-hosted-mcp-green" ]]

new_root open-mcp-registration
printf 'UNCHANGED_FIXTURE=yes\n' >> "$root/.env"
deploy
if TEST_FAILURE=public deploy false open prefer; then exit 1; fi
check_route blue
[[ $(cat "$root/.env") = UNCHANGED_FIXTURE=yes ]]
deploy false open prefer
check_route green
grep -Fxq 'ORKA_HOSTED_MCP_ENABLED=true' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_OPEN_REGISTRATION=true' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_PREFER_STANDALONE=true' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_REDIRECT_URIS=https://claude.ai/api/mcp/auth_callback' "$root/.env"
deploy
grep -Fxq 'ORKA_HOSTED_MCP_OPEN_REGISTRATION=true' "$root/.env"
deploy false enable
grep -Fxq 'ORKA_HOSTED_MCP_PREFER_STANDALONE=true' "$root/.env"
grep -Fxq 'ORKA_HOSTED_MCP_REDIRECT_URIS=https://claude.ai/api/mcp/auth_callback' "$root/.env"
if grep -q 'ORKA_HOSTED_MCP_OPEN_REGISTRATION' "$root/.env"; then exit 1; fi

new_root retention-cutover
deploy
if TEST_FAILURE=public deploy false unchanged unchanged unchanged disable disable true; then exit 1; fi
grep -qxF '# orka-retention-maintenance: true' "$root/routes/Caddyfile"
grep -qxF '# orka-retention-maintenance: true' "$TEST_LOG.state/route"
grep -q 'respond 503' "$root/routes/Caddyfile"
if grep -q 'reverse_proxy\|ORKA_BLOB_LINK_KEY=' "$root/routes/Caddyfile" "$root/.env"; then exit 1; fi
[[ -f "$TEST_LOG.state/orka-managed-api-blue.stopped" ]]
awk '/reload .*Maintenancefile/ { maintenance=NR }
  /stop --time 45 orka-managed-api-blue/ { stop=NR }
  /orka-server migrate/ { migrate=NR }
  END { exit !(maintenance && stop > maintenance && migrate > stop) }' "$TEST_LOG"
if deploy; then exit 1; fi
grep -q 'Resume the pending retention cutover' "$root/output"
deploy false unchanged unchanged unchanged disable disable true
check_route green
grep -Eq '^ORKA_BLOB_LINK_KEY=[0-9a-f]{64}$' "$root/.env"
key_before=$(sed -n '/^ORKA_BLOB_LINK_KEY=/p' "$root/.env")
deploy
check_route blue
test "$key_before" = "$(sed -n '/^ORKA_BLOB_LINK_KEY=/p' "$root/.env")"

new_root hosted-mcp-backfill
deploy
if deploy false unchanged unchanged unchanged unchanged unchanged false true; then exit 1; fi
grep -q 'Hosted MCP must be enabled' "$root/output"
if TEST_FAILURE=public deploy false open unchanged unchanged disable disable false true; then exit 1; fi
if grep -q 'compose exec -T db psql' "$TEST_LOG"; then exit 1; fi
deploy false open unchanged unchanged disable disable false true
awk '/verify-deployment \/run\/orka.env/ { verify=NR }
  /psql .*finish=rollback/ { preview=NR }
  /psql .*finish=commit/ { apply=NR }
  END { exit !(verify && preview > verify && apply > preview) }' "$TEST_LOG"

echo 'Managed deployment lifecycle checks passed.'
