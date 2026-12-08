#!/bin/bash
set -uo pipefail
cd "$(dirname "$0")/.."
checks=(
  "repository|bun run check:repository"
  "lint|bun lint"
  "format|bun fmt --check"
  "types|bun check"
  "unit tests|bun test --isolate=modules --parallel --timings=tests/timings.json"
  "build|bun run build"
)
logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT
pids=()
for index in "${!checks[@]}"; do
  command=${checks[$index]#*|}
  (
    export LC_ALL=C
    TIMEFORMAT='%3R'
    { time bash -c "$command" >"$logs/$index.log" 2>&1; } 2>"$logs/$index.time"
    status=$?
    IFS=. read -r seconds fraction <"$logs/$index.time"
    printf '%s %s\n' "$status" "$((10#$seconds * 1000 + 10#$fraction))" >"$logs/$index.result"
  ) &
  pids+=($!)
done
wait "${pids[@]}"
failed=0
for index in "${!checks[@]}"; do
  name=${checks[$index]%%|*}
  if [[ ! -s "$logs/$index.result" ]] || ! read -r status millis <"$logs/$index.result"; then
    failed=1
    echo "::error title=$name failed::No result from the check worker"
    continue
  fi
  if [ "$status" -ne 0 ]; then
    failed=1
    echo "::group::✗ $name failed (${millis} ms): ${checks[$index]#*|}"
    cat "$logs/$index.log"
    echo "::endgroup::"
  else
    echo "✓ $name (${millis} ms)"
  fi
done
if [ "$failed" -ne 0 ]; then
  echo
  for index in "${!checks[@]}"; do
    [[ -s "$logs/$index.result" ]] || continue
    read -r status _ <"$logs/$index.result"
    [ "$status" -ne 0 ] && echo "::error title=${checks[$index]%%|*} failed::${checks[$index]#*|}"
  done
fi
exit "$failed"
