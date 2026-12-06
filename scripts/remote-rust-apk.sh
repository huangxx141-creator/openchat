#!/usr/bin/env bash
# Package already-built NDK libraries; only source and signed internal test APKs are transferred.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
[[ ! -f "$repo/.env.local" ]] || source "$repo/.env.local"
slot="${1:?supply the NDK slot}"; out="${2:?supply a new local output directory}"
[[ "$slot" =~ ^[A-Za-z0-9_-]+$ ]] || exit 2
host="${WEIYI_REMOTE_HOST:?missing build host}"
root="${WEIYI_REMOTE_BUILD_ROOT:?missing build root}"; root="${root//\\//}"
[[ "$root" =~ ^[a-zA-Z]:/[a-zA-Z0-9_./-]+$ ]] || { echo "Unsupported build root" >&2; exit 2; }
run="oc$(date +%s)_$$_$RANDOM"; remote="$root/tmp/$run"
localtmp="$(mktemp -d)"; trap 'rm -rf "$localtmp"' EXIT
mkdir -p "$out"
for abi in arm64-v8a universal; do
  [[ ! -e "$out/OpenChat-Rust-0.2.1-$abi.apk" ]] || { echo "Output exists" >&2; exit 1; }
done
COPYFILE_DISABLE=1 tar -C "$repo/apps/openchat_android" --exclude='._*' --exclude='.DS_Store' -czf "$localtmp/src.tgz" build_preview.py src
scp -q -o BatchMode=yes "$localtmp/src.tgz" "$host:$remote.tgz"
scp -q -o BatchMode=yes "$repo/scripts/package-rust-preview.ps1" "$host:$remote.ps1"
ssh -n -o BatchMode=yes "$host" "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $remote.ps1 -Root $root -Slot $slot -Run $run"
for abi in arm64-v8a universal; do
  scp -q -o BatchMode=yes "$host:$remote-$abi.apk" "$localtmp/$abi.apk"
  unzip -tq "$localtmp/$abi.apk"
  cp -n "$localtmp/$abi.apk" "$out/OpenChat-Rust-0.2.1-$abi.apk"
done
ssh -n -o BatchMode=yes "$host" "powershell -NoProfile -NonInteractive -Command \"Remove-Item -LiteralPath '$remote.tgz','$remote.ps1','$remote-arm64-v8a.apk','$remote-universal.apk'\""
