#!/usr/bin/env bash
# Sourced by the host deployment script and the managed image test.
write_route() {
  local public_template=$1 private_template=$2 output=$3 upstream=$4
  local hosted_hostname=${5:-} hosted_upstream=${6:-}
  [[ "$upstream" =~ ^[a-z0-9][a-z0-9-]*$ ]] || return 1
  grep -qE '^[[:space:]]*reverse_proxy api:8080$' "$public_template" || return 1
  if [[ -n "$hosted_hostname" ]]; then
    [[ "$hosted_hostname" =~ ^[a-z0-9][a-z0-9.-]*[a-z0-9]$ && "$hosted_upstream" =~ ^orka-managed-hosted-mcp-(blue|green)$ ]] || return 1
    [[ -f "${private_template%/*}/Caddyfile.hosted-mcp" ]] || return 1
  fi
  {
    printf '# orka-api-upstream: %s\n' "$upstream"
    if [[ -n "$hosted_hostname" ]]; then
      printf '# orka-hosted-mcp-upstream: %s\n' "$hosted_upstream"
    fi
    sed -E "s/^([[:space:]]*reverse_proxy )api:8080$/\1$upstream:8080/" "$public_template"
    printf '\n'
    sed "s/__ORKA_UPSTREAM__/$upstream/g" "$private_template"
    if [[ -n "$hosted_hostname" ]]; then
      printf '\n'
      sed -e "s/__ORKA_MCP_HOSTNAME__/$hosted_hostname/g" \
        -e "s/__ORKA_MCP_UPSTREAM__/$hosted_upstream/g" "${private_template%/*}/Caddyfile.hosted-mcp"
    fi
  } > "$output"
}

reload_route() {
  docker compose exec -T caddy caddy reload --config "/etc/orka/$1" --adapter caddyfile
}

write_maintenance_route() {
  awk '
    /^[[:space:]]*import([[:space:]]|$)/ { exit 1 }
    /^[[:space:]]*reverse_proxy([[:space:]]|$)/ {
      if ($0 !~ /^[[:space:]]*reverse_proxy [a-z0-9-]+:(8080|8082|8090)[[:space:]]*$/) exit 1
      sub(/reverse_proxy .*/, "respond 503")
      proxy_count++
    }
    { print }
    END {
      if (proxy_count < 1) exit 1
      print "# orka-retention-maintenance: true"
    }
  ' "$1" > "$2"
}

switch_route() {
  local route_dir=$1
  shift
  if reload_route Candidatefile && "$@" && mv -f -- "$route_dir/Candidatefile" "$route_dir/Caddyfile"; then
    return 0
  fi
  if reload_route Caddyfile; then
    printf 'Candidate failed verification. Restored the previous API route.\n' >&2
  else
    printf 'Could not restore the previous API route. Both API containers were preserved.\n' >&2
  fi
  return 1
}
