#!/usr/bin/env bash
set -euo pipefail
umask 077
bundle=${1:?Usage: deploy-ssh.sh bundle-directory}
initialize=${2:-false}
retention_cutover=${RETENTION_CUTOVER:-false}
backfill_hosted_mcp=${BACKFILL_HOSTED_MCP:-false}
hosted_mcp=${HOSTED_MCP_MODE:-unchanged}
standalone_mcp=${STANDALONE_MCP_MODE:-unchanged}
team_compact_sessions=${TEAM_COMPACT_SESSIONS_MODE:-unchanged}
cli_login=${HOSTED_MCP_CLI_LOGIN_MODE:-unchanged}
skills_extension=${HOSTED_MCP_SKILLS_EXTENSION_MODE:-unchanged}
thencee_version=${THENCEE_VERSION:-}
if [[ -n "$thencee_version" ]]; then
  [[ "$cli_login" = enable && "$thencee_version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]
fi
case "$team_compact_sessions" in
  unchanged|enable|disable) ;;
  *) exit 2 ;;
esac
case "$cli_login" in
  unchanged|enable|disable) ;;
  *) exit 2 ;;
esac
case "$skills_extension" in
  unchanged|enable|disable) ;;
  *) exit 2 ;;
esac
case "$hosted_mcp" in
  unchanged|open|disable) ;;
  enable) : "${HOSTED_MCP_REDIRECT_URIS:?Set production variable HOSTED_MCP_REDIRECT_URIS}" ;;
  *) exit 2 ;;
esac
case "$standalone_mcp" in
  unchanged|disable) ;;
  stage|prefer) : "${HOSTED_MCP_PUBLIC_URL:?Set production variable HOSTED_MCP_PUBLIC_URL}" ;;
  *) exit 2 ;;
esac
: "${DEPLOY_SSH_HOST:?Set production secret DEPLOY_SSH_HOST}"
: "${DEPLOY_SSH_USER:?Set production secret DEPLOY_SSH_USER}"
: "${DEPLOY_SSH_KEY:?Set production secret DEPLOY_SSH_KEY}"
: "${DEPLOY_KNOWN_HOSTS:?Set production secret DEPLOY_KNOWN_HOSTS}"
: "${GH_TOKEN:?Missing package read token}"
: "${GITHUB_ACTOR:?Missing registry username}"
[[ "$DEPLOY_SSH_HOST" =~ ^[a-zA-Z0-9][a-zA-Z0-9.-]*$ ]]
[[ "$DEPLOY_SSH_USER" =~ ^[a-z_][a-z0-9_-]*$ ]]
[[ "$GITHUB_ACTOR" =~ ^[a-zA-Z0-9][a-zA-Z0-9_-]*(\[bot\])?$ ]]
[[ "$initialize" = true || "$initialize" = false ]]
[[ "$retention_cutover" = true || "$retention_cutover" = false ]]
[[ "$backfill_hosted_mcp" = true || "$backfill_hosted_mcp" = false ]]
image=$(cat "$bundle/image")
commit=$(cat "$bundle/commit")
[[ "$image" =~ ^ghcr.io/[a-z0-9_-]+/orka-api@sha256:[a-f0-9]{64}$ ]]
[[ "$commit" =~ ^[a-f0-9]{40}$ ]]
credentials=$(mktemp -d)
remote_stage=
cleanup() {
  if [[ -n "$remote_stage" ]]; then
    # All remote arguments are locally expanded after allowlist validation.
    # shellcheck disable=SC2029
    ssh "${options[@]}" "$destination" "rm -rf -- '$remote_stage'" || true
  fi
  rm -rf -- "$credentials"
}
trap cleanup EXIT
printf '%s\n' "$DEPLOY_SSH_KEY" > "$credentials/key"
printf '%s\n' "$DEPLOY_KNOWN_HOSTS" > "$credentials/known_hosts"
unset DEPLOY_SSH_KEY DEPLOY_KNOWN_HOSTS
options=(-i "$credentials/key" -o "UserKnownHostsFile=$credentials/known_hosts" -o StrictHostKeyChecking=yes -o BatchMode=yes -o IdentitiesOnly=yes -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=4)
destination="$DEPLOY_SSH_USER@$DEPLOY_SSH_HOST"
candidate_stage=$(ssh "${options[@]}" "$destination" 'umask 077; mktemp -d /tmp/orka-deploy.XXXXXXXX')
[[ "$candidate_stage" =~ ^/tmp/orka-deploy\.[a-zA-Z0-9]{8}$ ]]
remote_stage=$candidate_stage
scp "${options[@]}" "$bundle/deploy.tar" scripts/managed/deploy-managed.sh \
  scripts/managed/deploy-routing.sh "$destination:$remote_stage/"
if [[ "$hosted_mcp" = enable || "$hosted_mcp" = open ]]; then
  printf '%s' "${HOSTED_MCP_REDIRECT_URIS:-}" > "$credentials/hosted-mcp-callbacks"
  scp "${options[@]}" "$credentials/hosted-mcp-callbacks" "$destination:$remote_stage/"
fi
if [[ "$standalone_mcp" = stage || "$standalone_mcp" = prefer ]]; then
  printf '%s' "$HOSTED_MCP_PUBLIC_URL" > "$credentials/hosted-mcp-public-url"
  scp "${options[@]}" "$credentials/hosted-mcp-public-url" "$destination:$remote_stage/"
fi
# shellcheck disable=SC2029
printf '%s' "$GH_TOKEN" | ssh "${options[@]}" "$destination" \
  "bash '$remote_stage/deploy-managed.sh' /opt/orka-api '$remote_stage' '$image' '$commit' '$GITHUB_ACTOR' '$initialize' '$hosted_mcp' '$standalone_mcp' '$team_compact_sessions' '$cli_login' '$skills_extension' '$retention_cutover' '$backfill_hosted_mcp' '$thencee_version'"
printf '\nDeployment and public health checks passed.\n' >> "$GITHUB_STEP_SUMMARY"
