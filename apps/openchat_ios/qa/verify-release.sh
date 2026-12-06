#!/usr/bin/env bash
set -euo pipefail
app=${1:?pass the Release .app directory}
platform=${2:?pass IOS or IOSSIMULATOR}
case "$platform" in IOS|IOSSIMULATOR) ;; *) exit 2 ;; esac
root=$(cd "$(dirname "$0")/.." && pwd)
plist="$app/Info.plist"
exe="$app/$(plutil -extract CFBundleExecutable raw "$plist")"
[[ $(plutil -extract CFBundleIdentifier raw "$plist") == im.openchat.ios.preview ]]
[[ $(plutil -extract MinimumOSVersion raw "$plist") == 16.0 ]]
[[ $(xcrun vtool -show-build "$exe" | awk '$1 == "platform" {print $2}') == "$platform" ]]
cmp "$app/THIRD_PARTY_NOTICES.txt" "$root/Resources/THIRD_PARTY_NOTICES.txt"
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
strings - "$exe" > "$tmp"
if LC_ALL=C grep -Fq "$HOME/" "$tmp" || LC_ALL=C grep -Fq "$root/" "$tmp"; then
  echo 'Private build path found in Release executable; do not distribute.' >&2
  exit 1
fi
if [[ "$platform" == IOSSIMULATOR ]]; then codesign --verify --strict "$app"; fi
printf 'Verified platform=%s executable_bytes=%s\n' "$platform" "$(stat -f %z "$exe")"
