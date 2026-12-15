#!/bin/bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(jq -r '.packageManager | sub("^bun@"; "")' "$root/package.json")
binary=bun
case "${RUNNER_OS:-$(uname -s)}-${RUNNER_ARCH:-$(uname -m)}" in
  Linux-X64|Linux-x86_64) target=linux-x64 ;;
  Linux-ARM64|Linux-aarch64) target=linux-aarch64 ;;
  macOS-ARM64|Darwin-arm64) target=darwin-aarch64 ;;
  macOS-X64|Darwin-x86_64) target=darwin-x64 ;;
  Windows-X64) target=windows-x64; binary=bun.exe ;;
  Windows-ARM64) target=windows-aarch64; binary=bun.exe ;;
  *) echo "No bun build for ${RUNNER_OS:-$(uname -s)}-${RUNNER_ARCH:-$(uname -m)}" >&2; exit 1 ;;
esac
if [ "$(jq -r .version "$root/scripts/bun-integrity.json")" != "$version" ]; then
  echo "scripts/bun-integrity.json does not match packageManager bun@$version" >&2
  exit 1
fi
integrity=$(jq -r --arg t "$target" '.bun[$t]' "$root/scripts/bun-integrity.json")
dest=${1:-$HOME/.bun-pinned}
if [ "$binary" = bun.exe ]; then dest=$(cygpath -u "$dest"); fi
mkdir -p "$dest"
archive="$dest/bun-$target-$version.tgz"
curl -fsSL "https://registry.npmjs.org/@oven/bun-$target/-/bun-$target-$version.tgz" -o "$archive"
actual="sha512-$(openssl dgst -sha512 -binary "$archive" | base64 | tr -d '\n')"
if [ "$actual" != "$integrity" ]; then
  echo "bun $version for $target failed its integrity check" >&2
  exit 1
fi
tar -xzf "$archive" -C "$dest" --strip-components=2 "package/bin/$binary"
rm "$archive"
if [ "$binary" = bun ]; then
  chmod +x "$dest/bun"
  ln -sf bun "$dest/bunx"
fi
if [ -n "${GITHUB_PATH:-}" ]; then
  runner_path=$dest
  if [ "$binary" = bun.exe ]; then runner_path=$(cygpath -m "$dest"); fi
  printf '%s\n' "$runner_path" >> "$GITHUB_PATH"
fi
"$dest/$binary" --version
