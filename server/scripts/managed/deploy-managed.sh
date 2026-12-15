#!/usr/bin/env bash
# Runs on the Linux Docker host; registry token arrives only on stdin.
set -euo pipefail
umask 077
root=${1:?Missing deployment root}
stage=${2:?Missing upload directory}
image=${3:?Missing immutable image}
commit=${4:?Missing source commit}
registry_user=${5:?Missing registry username}
initialize=${6:-false}
hosted_mcp=${7:-unchanged}
standalone_mcp=${8:-unchanged}
team_compact_sessions=${9:-unchanged}
cli_login=${10:-unchanged}
skills_extension=${11:-unchanged}
retention_cutover=${12:-false}
backfill_hosted_mcp=${13:-false}
thencee_version=${14:-}
fail() { printf '%s\n' "$*" >&2; exit 1; }
# Accept a DNS hostname, with no user info, port, query or suffix path.
mcp_url_pattern='^https://([a-z0-9]([a-z0-9.-]*[a-z0-9])?)/mcp$'
[[ "$root" = /* && "$stage" = /* ]]
[[ "$image" =~ ^ghcr.io/[a-z0-9_-]+/orka-api@sha256:[a-f0-9]{64}$ ]]
[[ "$commit" =~ ^[a-f0-9]{40}$ ]]
[[ "$initialize" = true || "$initialize" = false ]]
[[ "$retention_cutover" = true || "$retention_cutover" = false ]]
[[ "$backfill_hosted_mcp" = true || "$backfill_hosted_mcp" = false ]]
if [[ "$retention_cutover" = true && "$initialize" = true ]]; then
  fail 'Retention cutover requires existing blue-green ingress.'
fi
case "$hosted_mcp" in
  unchanged|enable|open|disable) ;;
  *) fail 'Use unchanged, enable, open or disable for Hosted MCP.' ;;
esac
case "$standalone_mcp" in
  unchanged|stage|prefer|disable) ;;
  *) fail 'Use unchanged, stage, prefer or disable for standalone Hosted MCP.' ;;
esac
case "$team_compact_sessions" in
  unchanged|enable|disable) ;;
  *) fail 'Use unchanged, enable or disable for compact team sessions.' ;;
esac
case "$cli_login" in
  unchanged|enable|disable) ;;
  *) fail 'Use unchanged, enable or disable for thencee CLI sign-in.' ;;
esac
case "$skills_extension" in
  unchanged|enable|disable) ;;
  *) fail 'Use unchanged, enable or disable for the MCP Skills extension.' ;;
esac
if [[ -n "$thencee_version" ]]; then
  [[ "$cli_login" = enable && "$thencee_version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] ||
    fail 'A stable thencee version requires enabling CLI sign-in.'
fi
if [[ "$hosted_mcp" = disable ]]; then
  [[ "$standalone_mcp" != stage && "$standalone_mcp" != prefer ]] ||
    fail 'Enable Hosted MCP before activating its standalone endpoint.'
  [[ "$cli_login" != enable ]] || fail 'Enable Hosted MCP before turning on thencee CLI sign-in.'
  [[ "$skills_extension" != enable ]] || fail 'Enable Hosted MCP before turning on the MCP Skills extension.'
  standalone_mcp=disable
  cli_login=disable
  skills_extension=disable
fi
[[ -d "$root" && -f "$root/.env" ]] || fail 'Prepare the deployment directory and private .env first.'
[[ $(stat -c %a "$root/.env") = 600 ]] || fail 'Set server .env permissions to 600.'
# The bootstrap service dependency and this check prevent writing to an unmounted EBS path.
mountpoint -q /srv/orka || fail '/srv/orka must be a mounted data volume.'
exec 9> "$root/deploy.lock"
flock -w 60 9 || fail 'Another deployment holds the host lock.'
route_dir="$root/routes"
mkdir -p "$root/releases" "$route_dir"
release=$(mktemp -d "$root/releases/$commit.XXXXXXXX")
tar -xf "$stage/deploy.tar" -C "$release"
private_template="$release/deploy/cloud/Caddyfile"
[[ -f "$private_template" && -f "$release/deploy/cloud/rollout.yml" ]] || fail 'Select a release that supports blue-green deployment.'
printf '%s\n' "$image" > "$release/image"
printf '%s\n' "$commit" > "$release/commit"
# shellcheck source=scripts/managed/deploy-routing.sh
source "$stage/deploy-routing.sh"
export DOCKER_CONFIG
DOCKER_CONFIG=$(mktemp -d)
route_switch_pending=false
deployment_env="$root/.env"
blob_env=
cleanup() {
  local status=$?
  if [[ "$route_switch_pending" = true && -f "$route_dir/Caddyfile" ]]; then
    reload_route Caddyfile || printf 'Could not restore the saved route. Both API containers were preserved.\n' >&2
  fi
  if [[ "$deployment_env" != "$root/.env" ]]; then
    rm -f -- "$deployment_env"
  fi
  if [[ -n "$blob_env" ]]; then
    rm -f -- "$blob_env"
  fi
  rm -rf -- "$DOCKER_CONFIG"
  if [[ "$status" != 0 ]]; then
    printf 'Deployment failed. Attempt: %s. Inspect the saved Caddy route and candidate before retrying.\n' "$release" >&2
  fi
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ "$hosted_mcp" != unchanged || "$standalone_mcp" != unchanged || "$team_compact_sessions" != unchanged || "$cli_login" != unchanged ||
  "$skills_extension" != unchanged ]]; then
  deployment_env=$(mktemp "$root/.env.hosted-mcp.XXXXXXXX")
  # Preserve all other settings. The candidate gets its own config until public checks pass.
  awk -v hosted="$hosted_mcp" -v standalone="$standalone_mcp" -v compact="$team_compact_sessions" -v cli="$cli_login" \
    -v skills="$skills_extension" -v thencee="$thencee_version" '
    hosted != "unchanged" && /^[[:space:]]*(export[[:space:]]+)?ORKA_HOSTED_MCP_(ENABLED|OPEN_REGISTRATION|REDIRECT_URIS)[[:space:]]*=/ { next }
    standalone != "unchanged" && /^[[:space:]]*(export[[:space:]]+)?ORKA_HOSTED_MCP_(PUBLIC_URL|PREFER_STANDALONE|GATEWAY_KEY)[[:space:]]*=/ { next }
    compact != "unchanged" && /^[[:space:]]*(export[[:space:]]+)?ORKA_TEAM_COMPACT_SESSIONS[[:space:]]*=/ { next }
    cli != "unchanged" && /^[[:space:]]*(export[[:space:]]+)?ORKA_HOSTED_MCP_CLI_LOGIN[[:space:]]*=/ { next }
    skills != "unchanged" && /^[[:space:]]*(export[[:space:]]+)?ORKA_HOSTED_MCP_SKILLS_EXTENSION[[:space:]]*=/ { next }
    (thencee != "" || hosted == "disable") && /^[[:space:]]*(export[[:space:]]+)?ORKA_THENCEE_PACKAGE[[:space:]]*=/ { next }
    { print }
  ' "$root/.env" > "$deployment_env"
  case "$team_compact_sessions" in
    enable) printf 'ORKA_TEAM_COMPACT_SESSIONS=true\n' >> "$deployment_env" ;;
    disable) printf 'ORKA_TEAM_COMPACT_SESSIONS=false\n' >> "$deployment_env" ;;
  esac
  if [[ -n "$thencee_version" ]]; then
    printf 'ORKA_THENCEE_PACKAGE=thencee@%s\n' "$thencee_version" >> "$deployment_env"
  fi
  case "$cli_login" in
    enable) printf 'ORKA_HOSTED_MCP_CLI_LOGIN=true\n' >> "$deployment_env" ;;
    disable) printf 'ORKA_HOSTED_MCP_CLI_LOGIN=false\n' >> "$deployment_env" ;;
  esac
  # Hosted MCP answers 401 before it reads a request, so no public check can
  # confirm this setting. check-deployment validates it.
  case "$skills_extension" in
    enable) printf 'ORKA_HOSTED_MCP_SKILLS_EXTENSION=true\n' >> "$deployment_env" ;;
    disable) printf 'ORKA_HOSTED_MCP_SKILLS_EXTENSION=false\n' >> "$deployment_env" ;;
  esac
  case "$hosted_mcp" in
    enable|open)
      redirects=$(cat "$stage/hosted-mcp-callbacks")
      [[ ${#redirects} -le 4096 && "$redirects" =~ ^[a-zA-Z0-9:/?.,_%+@~=\&-]*$ ]] ||
        fail 'Provide comma-separated Hosted MCP callback URLs.'
      [[ "$hosted_mcp" = open || -n "$redirects" ]] || fail 'Allowlisted Hosted MCP requires callback URLs.'
      printf 'ORKA_HOSTED_MCP_ENABLED=true\nORKA_HOSTED_MCP_REDIRECT_URIS=%s\n' "$redirects" >> "$deployment_env"
      if [[ "$hosted_mcp" = open ]]; then
        printf 'ORKA_HOSTED_MCP_OPEN_REGISTRATION=true\n' >> "$deployment_env"
      fi
      ;;
    disable)
      printf 'ORKA_HOSTED_MCP_ENABLED=false\n' >> "$deployment_env"
      ;;
  esac
  if [[ "$standalone_mcp" = stage || "$standalone_mcp" = prefer ]]; then
    mcp_url=$(cat "$stage/hosted-mcp-public-url")
    [[ "$mcp_url" =~ $mcp_url_pattern ]] ||
      fail 'Use an https://hostname/mcp URL for standalone Hosted MCP.'
    gateway_key=$(sed -nE 's/^ORKA_HOSTED_MCP_GATEWAY_KEY=([0-9a-f]{64})$/\1/p' "$root/.env")
    if [[ -z "$gateway_key" ]]; then
      gateway_key=$(openssl rand -hex 32)
    fi
    [[ "$gateway_key" =~ ^[a-f0-9]{64}$ ]] || fail 'The standalone Hosted MCP key is invalid.'
    prefer_standalone=false
    [[ "$standalone_mcp" != prefer ]] || prefer_standalone=true
    printf 'ORKA_HOSTED_MCP_PUBLIC_URL=%s\nORKA_HOSTED_MCP_GATEWAY_KEY=%s\nORKA_HOSTED_MCP_PREFER_STANDALONE=%s\n' \
      "$mcp_url" "$gateway_key" "$prefer_standalone" >> "$deployment_env"
    unset gateway_key
  fi
fi

docker login ghcr.io --username "$registry_user" --password-stdin >/dev/null
docker pull "$image" >/dev/null
[[ $(docker image inspect --format '{{ index .Config.Labels "org.opencontainers.image.revision" }}' "$image") = "$commit" ]] || fail 'Image revision does not match the release commit.'
export COMPOSE_PROJECT_NAME=orka-managed COMPOSE_ENV_FILES="$deployment_env"
export ORKA_ROUTES_DIR="$route_dir" ORKA_IMAGE="$image"
export COMPOSE_FILE="$release/deploy/ec2/compose.yml:$release/deploy/cloud/compose.yml:$release/deploy/cloud/rollout.yml"
if [[ "$retention_cutover" = true ]]; then
  blob_key_configured=$(docker compose config --environment |
    awk '/^ORKA_BLOB_LINK_KEY=./ { set = 1 } END { print set ? "true" : "false" }')
  if [[ "$blob_key_configured" = false ]]; then
    blob_env=$(mktemp "$root/.env.blob-links.XXXXXXXX")
    awk '!/^[[:space:]]*(export[[:space:]]+)?ORKA_BLOB_LINK_KEY[[:space:]]*=/' "$deployment_env" > "$blob_env"
    blob_key=$(openssl rand -hex 32)
    [[ "$blob_key" =~ ^[a-f0-9]{64}$ ]] || fail 'Could not generate the signed blob link key.'
    printf '\nORKA_BLOB_LINK_KEY=%s\n' "$blob_key" >> "$blob_env"
    unset blob_key
    if [[ "$deployment_env" = "$root/.env" ]]; then
      deployment_env=$blob_env
    else
      mv -f -- "$blob_env" "$deployment_env"
    fi
    blob_env=
    export COMPOSE_ENV_FILES="$deployment_env"
  fi
fi
docker run --rm --network none --user 0 --entrypoint orka-server \
  -v "$deployment_env:/run/orka.env:ro" "$image" check-deployment /run/orka.env --cloud
docker run --rm --network none --user 0 --entrypoint orka-server \
  -v "$deployment_env:/run/orka.env:ro" "$image" check-data-root /run/orka.env
docker compose config --quiet
routing_env=$(docker compose config --environment | grep -E '^(CADDY_CONFIG|DOMAIN|ORKA_HOSTED_MCP_(ENABLED|PUBLIC_URL|PREFER_STANDALONE|CLI_LOGIN)|ORKA_TEAM_COMPACT_SESSIONS)=')
caddy_config=$(sed -n 's/^CADDY_CONFIG=//p' <<< "$routing_env")
api_domain=$(sed -n 's/^DOMAIN=//p' <<< "$routing_env")
hosted_enabled=$(sed -n 's/^ORKA_HOSTED_MCP_ENABLED=//p' <<< "$routing_env")
backfill_script="$release/scripts/enable-hosted-mcp-for-existing-projects.sh"
if [[ "$backfill_hosted_mcp" = true ]]; then
  [[ "$hosted_enabled" = true && -f "$backfill_script" ]] ||
    fail 'Hosted MCP must be enabled and the release must include the backfill script.'
fi
mcp_url=$(sed -n 's/^ORKA_HOSTED_MCP_PUBLIC_URL=//p' <<< "$routing_env")
prefer_standalone=$(sed -n 's/^ORKA_HOSTED_MCP_PREFER_STANDALONE=//p' <<< "$routing_env")
compact_enabled=$(sed -n 's/^ORKA_TEAM_COMPACT_SESSIONS=//p' <<< "$routing_env")
# As in the API: false, 0, off or no, in any case, turns compact team sessions
# off, and every other value, or none, leaves them on.
case "${compact_enabled,,}" in
  false|0|off|no) compact_enabled=false ;;
  *) compact_enabled=true ;;
esac
cli_enabled=$(sed -n 's/^ORKA_HOSTED_MCP_CLI_LOGIN=//p' <<< "$routing_env")
cli_enabled=${cli_enabled:-false}
# Orka Cloud signs blob links only with a key. Read whether it is set, never
# the key itself.
blob_links=$(docker compose config --environment |
  awk '/^ORKA_BLOB_LINK_KEY=./ { set = 1 } END { print set ? "true" : "false" }')
mcp_hostname=
if [[ -n "$mcp_url" ]]; then
  [[ "$hosted_enabled" = true && "$mcp_url" =~ $mcp_url_pattern ]] ||
    fail 'A standalone endpoint requires Hosted MCP and an https://hostname/mcp URL.'
  mcp_hostname=${BASH_REMATCH[1]}
  [[ "$mcp_hostname" != "$api_domain" ]] || fail 'Use a distinct hostname for standalone Hosted MCP.'
fi
case "${caddy_config:-Caddyfile}" in
  Caddyfile|Caddyfile.ip) public_template="$release/deploy/ec2/${caddy_config:-Caddyfile}" ;;
  *) fail 'Managed rollout supports CADDY_CONFIG=Caddyfile or Caddyfile.ip.' ;;
esac

save_pointer() {
  ln -s "$release" "$release/$1.next"
  mv -Tf -- "$release/$1.next" "$root/$1"
}

check_readiness() {
  local name=$1 state
  for ((attempt=0; attempt<60; attempt++)); do
    state=$(docker inspect --format '{{.State.Status}} {{if .State.Health}}{{.State.Health.Status}}{{end}}' "$name") || return 1
    case "$state" in
      'running healthy') return 0 ;;
      exited* | dead*) break ;;
    esac
    sleep 2
  done
  printf 'Container failed readiness: %s\n' "$name" >&2
  return 1
}

container_exists() {
  docker container inspect "$1" >/dev/null 2>&1
}

retire_container() {
  if container_exists "$1"; then
    if [[ $(docker inspect --format '{{.State.Running}}' "$1") = true ]]; then
      docker stop --time 45 "$1" >/dev/null
    fi
    docker rm "$1" >/dev/null
  fi
}

# Succeeds when the public API advertises the capability exactly when it is on.
public_capability() {
  curl --fail --silent --show-error --max-time 15 "https://$api_domain/v2/instance" |
    python3 -c '
import json
import sys
body = json.load(sys.stdin)
sys.exit(0 if (body.get(sys.argv[1]) == 1) == (sys.argv[2] == "true") else 1)
' "$1" "$2"
}

verify_public() {
  docker run --rm --user 0 --entrypoint orka-server \
    -v "$deployment_env:/run/orka.env:ro" "$image" verify-deployment /run/orka.env || return
  if [[ "$team_compact_sessions" != unchanged || "$compact_enabled" = true ]] &&
    ! public_capability teamCompactSessions "$compact_enabled"; then
    printf 'The public API did not match the requested compact team session capability.\n' >&2
    return 1
  fi
  if [[ "$cli_login" != unchanged || "$cli_enabled" = true ]] &&
    ! public_capability cliLogin "$cli_enabled"; then
    printf 'The public API did not match the requested thencee CLI sign-in capability.\n' >&2
    return 1
  fi
  if [[ -n "$thencee_version" ]] &&
    ! curl --fail --silent --show-error --max-time 15 "https://$api_domain/v2/instance" |
      python3 -c '
import json
import sys
server = json.load(sys.stdin).get("hostedMcpServer", {})
sys.exit(0 if server.get("cliLogin") is True and server.get("thenceePackage") == sys.argv[1] else 1)
' "thencee@$thencee_version"; then
    printf 'The public API did not advertise the published thencee package for CLI sign-in.\n' >&2
    return 1
  fi
  if ! public_capability blobLinks "$blob_links"; then
    printf 'The public API must offer signed blob links exactly when ORKA_BLOB_LINK_KEY is set.\n' >&2
    return 1
  fi
  if [[ -n "$mcp_candidate" ]]; then
    check_readiness "$mcp_candidate" || return
    # Recheck after routing now points to the candidate API, even if the old API was healthy.
    docker exec "$mcp_candidate" orka-server healthcheck || return
  fi
  if [[ "$prefer_standalone" = true ]]; then
    local metadata_url="https://$mcp_hostname/.well-known/oauth-protected-resource/mcp"
    local challenge
    curl --fail --silent --show-error --max-time 15 "$metadata_url" |
      python3 -c '
import json
import sys
body = json.load(sys.stdin)
sys.exit(0 if body.get("resource") == sys.argv[1] and body.get("authorization_servers") == [sys.argv[2]] else 1)
' "$mcp_url" "https://$api_domain/hosted-mcp" || {
      printf 'The standalone Hosted MCP endpoint needs valid public DNS, TLS and discovery metadata.\n' >&2
      return 1
    }
    challenge=$(curl --silent --show-error --max-time 15 --output /dev/null --dump-header - \
      --header 'Content-Type: application/json' --data '{"jsonrpc":"2.0","method":"initialize","id":1}' "$mcp_url") || return
    if ! grep -qE '^HTTP/[^ ]+ 401([[:space:]]|$)' <<< "$challenge" ||
       ! grep -Fqi "resource_metadata=\"$metadata_url\"" <<< "$challenge"; then
      printf 'The standalone Hosted MCP endpoint did not return its authorization challenge.\n' >&2
      return 1
    fi
    if [[ $(grep -ic '^content-type:' <<< "$challenge") != 1 ]] ||
       ! grep -Eiq '^content-type:[[:blank:]]*application/json([[:blank:]]*;[^,]+)?[[:space:]]*$' <<< "$challenge"; then
      printf 'The standalone Hosted MCP endpoint needs a single application/json Content-Type.\n' >&2
      return 1
    fi
  fi
}

legacy=orka-managed-api-1
blue=orka-managed-api-blue
green=orka-managed-api-green
mcp_blue=orka-managed-hosted-mcp-blue
mcp_green=orka-managed-hosted-mcp-green
serving=
mcp_serving=
mcp_candidate=
if [[ -f "$route_dir/Caddyfile" ]]; then
  if grep -qxF '# orka-retention-maintenance: true' "$route_dir/Caddyfile" && [[ "$retention_cutover" != true ]]; then
    fail 'Resume the pending retention cutover in maintenance mode.'
  fi
  IFS= read -r route < "$route_dir/Caddyfile"
  serving=${route#\# orka-api-upstream: }
  case "$serving" in
    "$legacy"|"$blue"|"$green") ;;
    *) fail 'Saved Caddyfile is missing a valid managed API upstream.' ;;
  esac
  mcp_serving=$(sed -n '2s/^# orka-hosted-mcp-upstream: //p' "$route_dir/Caddyfile")
  case "$mcp_serving" in
    ""|"$mcp_blue"|"$mcp_green") ;;
    *) fail 'Saved Caddyfile has an invalid standalone Hosted MCP upstream.' ;;
  esac
elif container_exists "$legacy"; then
  [[ "$initialize" = true ]] || fail 'Initialize blue-green ingress in a maintenance window before the first rollout.'
  check_readiness "$legacy"
  serving=$legacy
else
  if [[ ! -f "$route_dir/bootstrap" ]]; then
    [[ -z $(docker ps -aq --filter label=com.docker.compose.project=orka-managed) ]] || fail 'Existing containers require explicit managed ingress recovery.'
    docker run --rm --network none --user 0 --entrypoint orka-server \
      -v /srv/orka:/run/data:ro "$image" check-empty-database /run/data/postgres
    touch "$route_dir/bootstrap"
  fi
  docker compose up -d --wait --wait-timeout 180 db auth
fi

ingress_installed=false
if [[ -n "$serving" ]]; then
  if docker compose exec -T caddy test -r /etc/orka/Caddyfile 2>/dev/null; then
    # Reconcile the running proxy with the saved route after an interrupted cutover.
    reload_route Caddyfile
    ingress_installed=true
  else
    [[ "$initialize" = true || -f "$route_dir/bootstrap" ]] || fail 'Managed ingress is unavailable. Recover it before deploying.'
  fi
fi

# Use the actual running auth service. Routine deploys do not reconcile its
# image, the database, or Caddy against a new release's Compose bundle.
auth_id=$(docker compose ps -q auth)
[[ -n "$auth_id" && $(docker inspect --format '{{.State.Health.Status}}' "$auth_id") = healthy ]] || fail 'GoTrue must be healthy before starting a candidate.'
if [[ "$retention_cutover" = true ]]; then
  [[ "$ingress_installed" = true ]] || fail 'Retention cutover requires existing blue-green ingress.'
  if ! grep -qxF '# orka-retention-maintenance: true' "$route_dir/Caddyfile"; then
    write_maintenance_route "$route_dir/Caddyfile" "$route_dir/Maintenancefile"
    reload_route Maintenancefile
    mv -f -- "$route_dir/Maintenancefile" "$route_dir/Caddyfile"
  fi
  # Shut down the old API before migrations and keep maintenance as the saved fallback.
  for previous in "$mcp_serving" "$serving"; do
    if [[ -n "$previous" ]] && container_exists "$previous" &&
      [[ $(docker inspect --format '{{.State.Running}}' "$previous") = true ]]; then
      docker stop --time 45 "$previous" >/dev/null
    fi
  done
fi
candidate=$blue
[[ "$serving" != "$blue" ]] || candidate=$green
save_pointer active
retire_container "$candidate"

# Applying an additive schema change is a one-shot release operation, outside
# the serving processes and while the current slot still handles traffic.
docker compose run --rm -T --no-deps --pull never api orka-server migrate
# Compose one-offs do not use the api service alias. The container's name is
# resolvable on the existing Compose network and uniquely identifies the slot.
docker compose run -d -T --no-deps --pull never --name "$candidate" \
  -e "ORKA_TEAM_COMPACT_SESSIONS=$compact_enabled" api
check_readiness "$candidate"
docker exec "$candidate" orka-server verify-candidate
# Compose one-offs omit the service's restart policy. Reboot recovery must
# bring back the API named in the saved ingress route.
docker update --restart unless-stopped "$candidate" >/dev/null
if [[ -n "$mcp_hostname" ]]; then
  mcp_candidate=$mcp_blue
  [[ "$mcp_serving" != "$mcp_blue" ]] || mcp_candidate=$mcp_green
  retire_container "$mcp_candidate"
  docker compose run -d -T --no-deps --pull never --name "$mcp_candidate" hosted-mcp
  docker update --restart unless-stopped "$mcp_candidate" >/dev/null
fi

# The collector shares the API's release image but remains up on its existing
# version during an API deployment. Start it if it has not been installed.
docker compose up -d --no-deps --no-recreate --wait --wait-timeout 120 health-monitor
if [[ "$ingress_installed" = false ]]; then
  # First provisioning starts on the candidate. Legacy adoption first installs
  # the persistent ingress on the old API so failed verification can restore it.
  if [[ -n "$serving" ]]; then
    write_route "$public_template" "$private_template" "$route_dir/Installfile" "$serving"
  else
    write_route "$public_template" "$private_template" "$route_dir/Installfile" "$candidate" "$mcp_hostname" "$mcp_candidate"
  fi
  mv -f -- "$route_dir/Installfile" "$route_dir/Caddyfile"
  docker compose up -d --no-deps --wait --wait-timeout 120 caddy
fi

if [[ -n "$serving" ]]; then
  write_route "$public_template" "$private_template" "$route_dir/Candidatefile" "$candidate" "$mcp_hostname" "$mcp_candidate"
  route_switch_pending=true
  switch_route "$route_dir" verify_public
  route_switch_pending=false
else
  verify_public
fi
if [[ "$deployment_env" != "$root/.env" ]]; then
  mv -f -- "$deployment_env" "$root/.env"
fi
save_pointer current
rm -f -- "$route_dir/bootstrap"
retire_container "$legacy"
if [[ -z "$mcp_hostname" ]]; then
  retire_container "$mcp_blue"
  retire_container "$mcp_green"
fi
printf 'Deployment verified: %s (%s)\n' "$commit" "$candidate"
if [[ "$backfill_hosted_mcp" = true ]]; then
  export COMPOSE_ENV_FILES="$root/.env"
  configured_projects=$(docker exec "$candidate" sh -c 'printf "%s" "${ORKA_HOSTED_MCP_PROJECT_IDS:-}"')
  export ORKA_HOSTED_MCP_PROJECT_IDS="$configured_projects"
  export PSQL='docker compose exec -T db psql -U postgres -d orka'
  bash "$backfill_script" --dry-run
  bash "$backfill_script"
fi
