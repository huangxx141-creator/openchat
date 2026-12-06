#!/usr/bin/env bash
set -euo pipefail

APP_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
REPO_ROOT="$(cd "$APP_ROOT/../.." && pwd)"
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/Library/Caches/OpenChat/host-smoke}"
export CARGO_TARGET_DIR

if ! command -v swiftc >/dev/null 2>&1; then
  echo "[openchat-ios] swiftc is required for the host bridge smoke" >&2
  exit 86
fi

cargo rustc --manifest-path "$REPO_ROOT/Cargo.toml" --lib --crate-type staticlib --locked --release -p weiyi-ffi --features ios-host
LIB="$CARGO_TARGET_DIR/release/libweiyi_ffi.a"
test -f "$LIB"

OUT_DIR=$(mktemp -d "${TMPDIR:-/tmp}/openchat-ios-smoke.XXXXXX")
trap 'rm -f "$OUT_DIR/bridge-smoke"; rmdir "$OUT_DIR"' EXIT

swiftc -import-objc-header "$REPO_ROOT/crates/weiyi-ffi/include/openchat_ios.h" "$APP_ROOT/qa/bridge-smoke.swift" "$LIB" -o "$OUT_DIR/bridge-smoke"
"$OUT_DIR/bridge-smoke"
