#!/bin/bash
set -euo pipefail

app=$(cd "${1:?Expected a bundled Thencee app}" && pwd)
installer=${2:?Expected an output .dmg path}
source "$(dirname "$0")/check-installer.sh"
[[ ! -d "$installer" ]] || { echo "Expected an output file: $installer" >&2; exit 1; }
output_dir=$(cd "$(dirname "$installer")" && pwd)
stage=$(mktemp -d "$output_dir/.orka-installer.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT

# Keep the disk entry compatible with drag-to-replace upgrades and existing hooks.
ditto "$app" "$stage/Orka.app"
prepare_installer_tools "$stage"
"$stage/venv/bin/dmgbuild" -s "$installer_assets/dmg-settings.py" -D app="$stage/Orka.app" -D here="$installer_assets" Thencee "$stage/Thencee.dmg"
check_installer "$stage/Thencee.dmg" "$stage"
mv -f "$stage/Thencee.dmg" "$installer"
echo "Installer check passed: $installer"
