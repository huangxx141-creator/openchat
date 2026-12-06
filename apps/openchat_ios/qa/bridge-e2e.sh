#!/usr/bin/env bash
set -euo pipefail

APP_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
REPO_ROOT=$(cd "$APP_ROOT/../.." && pwd)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/Library/Caches/OpenChat/host-smoke}"

cargo test \
  --manifest-path "$REPO_ROOT/Cargo.toml" \
  --locked \
  -p weiyi-e2e \
  --features ios-bridge \
  --test ios_c_bridge_e2e \
  -- \
  --test-threads=1 \
  --nocapture
