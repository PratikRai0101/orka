#!/bin/bash
set -euo pipefail
input=${1:?Expected a checked Thencee DMG}
checker="$(dirname "$0")/check-installer.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/orka-test-installer.XXXXXXXX")
mount="$work/mount"
image="$work/test.dmg"
mounted=false

detach() {
  # A runner process can briefly hold the disposable volume open.
  hdiutil detach "$mount" || hdiutil detach -force "$mount" || return 1
  mounted=false
}

cleanup() {
  if "$mounted"; then
    detach || return 1
  fi
  rm -rf "$work"
}
trap cleanup EXIT

attach() {
  hdiutil attach -nobrowse -noautoopen -mountpoint "$mount" "$image"
  mounted=true
}
expect_rejection() {
  if "$checker" "$image" > "$work/check.log" 2>&1; then
    echo "Installer check accepted the damaged image" >&2
    exit 1
  fi
  if ! grep -F "$1" "$work/check.log"; then
    echo "Expected installer check to report: $1" >&2
    cat "$work/check.log" >&2
    exit 1
  fi
}

mkdir "$mount"
hdiutil convert "$input" -format UDRW -o "$image"
attach
cp "$mount/.DS_Store" "$work/original-layout"
python3 - "$mount/.DS_Store" <<'PY'
from pathlib import Path
import sys

layout = Path(sys.argv[1])
records = layout.read_bytes()
# icvl is the default view, a four-character Finder type in a DS_Store record.
assert records.count(b"icvltypeicnv") == 1
layout.write_bytes(records.replace(b"icvltypeicnv", b"icvltypeNlsv"))
PY
detach
expect_rejection 'Finder must open in icon view'

attach
cp "$work/original-layout" "$mount/.DS_Store"
plutil -replace CFBundleIdentifier -string test.modified "$mount/Orka.app/Contents/Info.plist"
detach
expect_rejection 'mounted Orka.app signature is invalid'
