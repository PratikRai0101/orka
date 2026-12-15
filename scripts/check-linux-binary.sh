#!/usr/bin/env bash
# Usage: scripts/check-linux-binary.sh <binary>...
# Fails unless each glibc binary loads only the C runtime and needs glibc 2.34
# at most, as the thencee CLI guide promises. Containers and VMs without a
# desktop, such as Debian 12 and Ubuntu 22.04 images, can then run it.
set -euo pipefail

glibc_floor=2.34
runtime='^(libc\.so\.6|libm\.so\.6|libgcc_s\.so\.1|ld-linux-(x86-64|aarch64)\.so\.[12])$'
for binary in "$@"; do
  libraries=$(readelf --dynamic --wide "$binary" | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p')
  others=$(grep -Ev "$runtime" <<<"$libraries" || true)
  if [ -n "$others" ]; then
    echo "::error::$binary loads more than the C runtime: $(paste -sd ' ' <<<"$others")"
    exit 1
  fi
  # A binary without versioned glibc symbols, such as a static one, needs none.
  glibc=$(readelf --version-info --wide "$binary" | { grep -o 'GLIBC_[0-9][0-9.]*' || true; } | cut -d_ -f2 | sort -uV | tail -n 1)
  if [ -n "$glibc" ] && [ "$(printf '%s\n' "$glibc" "$glibc_floor" | sort -V | tail -n 1)" != "$glibc_floor" ]; then
    echo "::error::$binary needs glibc $glibc, newer than the $glibc_floor that thencee supports"
    exit 1
  fi
  loaded=$(paste -sd ' ' <<<"$libraries")
  echo "$binary loads ${loaded:-no libraries} and needs ${glibc:+glibc }${glibc:-no glibc version}"
done
