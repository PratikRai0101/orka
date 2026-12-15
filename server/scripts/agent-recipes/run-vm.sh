#!/bin/sh
set -eu
umask 077

: "${ORKA_AGENT_STATE_DIR:?Set ORKA_AGENT_STATE_DIR to the private recipe directory}"
helper_dir=$(dirname -- "$0")
result=$(mktemp "$ORKA_AGENT_STATE_DIR/.context.XXXXXXXX")
trap 'rm -f -- "$result"' EXIT
trap 'exit 1' HUP INT TERM

python3 -B "$helper_dir/read-context.py" context >"$result"
mv -f -- "$result" "$ORKA_AGENT_STATE_DIR/context.json"
