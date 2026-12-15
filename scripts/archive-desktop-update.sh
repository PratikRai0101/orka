#!/bin/bash
set -euo pipefail

app=${1:?Expected a bundled app}
archive=${2:?Expected an output .zip}
stage=$(mktemp -d "${TMPDIR:-/tmp}/thencee-update.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT

# Older updaters look for this exact archive root and replace the installed
# bundle in place. Keeping the filename also preserves integrations using it.
ditto "$app" "$stage/Orka.app"
codesign --verify --deep --strict "$stage/Orka.app"
ditto -c -k --sequesterRsrc --keepParent "$stage/Orka.app" "$archive"
