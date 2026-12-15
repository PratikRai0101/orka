#!/bin/bash
# Runs on bun install so every checkout gets the hk git hooks without a manual step.
set -euo pipefail
[ -n "${CI:-}" ] && exit 0
cd "$(dirname "$0")/.."
git rev-parse --git-dir >/dev/null 2>&1 || exit 0
if ! command -v hk >/dev/null; then
  echo "Orka's git hooks need hk 2.15 or later. Install it with 'brew install hk' or 'cargo install hk --locked', then run bun install again." >&2
  exit 1
fi
hk install
