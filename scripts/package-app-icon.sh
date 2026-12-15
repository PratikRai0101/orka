#!/bin/sh
set -eu

orka_workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
exec python3 "$orka_workspace/scripts/render-app-icon.py"
