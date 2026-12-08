#!/bin/bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
version=$(jq -r '.packageManager | sub("^bun@"; "")' "$root/package.json")
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) target=linux-x64 ;;
  Linux-aarch64) target=linux-aarch64 ;;
  Darwin-arm64) target=darwin-aarch64 ;;
  Darwin-x86_64) target=darwin-x64 ;;
  *) echo "No bun build for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac
if [ "$(jq -r .version "$root/scripts/bun-integrity.json")" != "$version" ]; then
  echo "scripts/bun-integrity.json does not match packageManager bun@$version" >&2
  exit 1
fi
integrity=$(jq -r --arg t "$target" '.bun[$t]' "$root/scripts/bun-integrity.json")
dest=${1:-$HOME/.bun-pinned}
mkdir -p "$dest"
archive="$dest/bun-$target-$version.tgz"
curl -fsSL "https://registry.npmjs.org/@oven/bun-$target/-/bun-$target-$version.tgz" -o "$archive"
actual="sha512-$(openssl dgst -sha512 -binary "$archive" | base64 | tr -d '\n')"
if [ "$actual" != "$integrity" ]; then
  echo "bun $version for $target failed its integrity check" >&2
  exit 1
fi
tar -xzf "$archive" -C "$dest" --strip-components=2 package/bin/bun
rm "$archive"
chmod +x "$dest/bun"
ln -sf bun "$dest/bunx"
if [ -n "${GITHUB_PATH:-}" ]; then echo "$dest" >> "$GITHUB_PATH"; fi
"$dest/bun" --version
