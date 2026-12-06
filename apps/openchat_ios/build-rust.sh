#!/bin/bash
set -euo pipefail
export PATH="${HOME}/.cargo/bin:/usr/bin:/bin:${PATH:-}"

APP_ROOT="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$APP_ROOT/../.." && pwd)"
PLATFORM="${PLATFORM_NAME:-${1:-}}"
CONFIGURATION="${CONFIGURATION:-${2:-Release}}"
ARCHS_VALUE="${ARCHS:-${3:-}}"

if [[ -z "$PLATFORM" ]]; then
  echo "[openchat-ios] PLATFORM_NAME is required (iphoneos or iphonesimulator)." >&2
  exit 64
fi
case "$PLATFORM" in
  iphoneos)
    SDK_NAME=iphoneos
    PRIMARY_TARGET=aarch64-apple-ios
    SECONDARY_TARGET=""
    ;;
  iphonesimulator)
    SDK_NAME=iphonesimulator
    if [[ "$ARCHS_VALUE" == *arm64* || -z "$ARCHS_VALUE" ]]; then
      PRIMARY_TARGET=aarch64-apple-ios-sim
      SECONDARY_TARGET=""
      [[ "$ARCHS_VALUE" == *x86_64* ]] && SECONDARY_TARGET=x86_64-apple-ios
    elif [[ "$ARCHS_VALUE" == *x86_64* ]]; then
      PRIMARY_TARGET=x86_64-apple-ios
      SECONDARY_TARGET=""
    else
      echo "[openchat-ios] no supported simulator architecture in ARCHS=$ARCHS_VALUE" >&2
      exit 64
    fi
    ;;
  *) echo "[openchat-ios] unsupported PLATFORM_NAME: $PLATFORM" >&2; exit 64 ;;
esac

if ! command -v xcrun >/dev/null 2>&1; then
  echo "[openchat-ios] xcrun is unavailable; install Xcode Command Line Tools." >&2
  exit 86
fi
if ! SDK_PATH="$(xcrun --sdk "$SDK_NAME" --show-sdk-path 2>/dev/null)" || [[ -z "$SDK_PATH" ]]; then
  echo "[openchat-ios] missing $SDK_NAME SDK. Reproduce with: xcrun --sdk $SDK_NAME --show-sdk-path" >&2
  exit 86
fi
export SDKROOT="$SDK_PATH"

if ! rustup target list --installed | grep -qx "$PRIMARY_TARGET"; then
  echo "[openchat-ios] Rust target $PRIMARY_TARGET is not installed. Run: rustup target add $PRIMARY_TARGET" >&2
  exit 86
fi

case "$CONFIGURATION" in
  Debug) PROFILE=dev; PROFILE_DIR=debug ;;
  *) PROFILE=ios-size; PROFILE_DIR=ios-size ;;
esac
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/openchat-ios-cargo-target}"

# Rust panic locations are embedded even after stripping. Do not ship a developer's account path.
if [[ "$PROFILE" == ios-size ]]; then
  # Vendored OpenSSL also records its configured module directory as literal C data.
  case "$CARGO_TARGET_DIR" in
    "$HOME"|"$HOME"/*) export CARGO_TARGET_DIR="$(getconf DARWIN_USER_CACHE_DIR)/OpenChat/cargo-ios" ;;
  esac
  separator=$'\x1f'
  flags=${CARGO_ENCODED_RUSTFLAGS:-}
  if [[ -z "$flags" && -n "${RUSTFLAGS:-}" ]]; then
    read -ra original_flags <<< "$RUSTFLAGS"
    for flag in "${original_flags[@]}"; do flags="${flags:+$flags$separator}$flag"; done
  fi
  for mapping in "$HOME=/build/home" "$REPO_ROOT=/src/openchat" "$CARGO_TARGET_DIR=/build/target"; do
    flags="${flags:+$flags$separator}--remap-path-prefix=$mapping"
  done
  export CARGO_ENCODED_RUSTFLAGS="$flags"
fi

cargo rustc --manifest-path "$REPO_ROOT/Cargo.toml" --locked -p weiyi-ffi --lib --crate-type staticlib --target "$PRIMARY_TARGET" --profile "$PROFILE"

OUT_DIR="${DERIVED_FILE_DIR:-${TMPDIR:-/tmp}/openchat-ios-rust}/rust/$PLATFORM/$CONFIGURATION"
mkdir -p "$OUT_DIR"
PRIMARY_LIB="$CARGO_TARGET_DIR/$PRIMARY_TARGET/$PROFILE_DIR/libweiyi_ffi.a"
FINAL_LIB="$OUT_DIR/libweiyi_ffi.a"

if [[ -n "$SECONDARY_TARGET" ]]; then
  if ! rustup target list --installed | grep -qx "$SECONDARY_TARGET"; then
    echo "[openchat-ios] Rust target $SECONDARY_TARGET is not installed. Run: rustup target add $SECONDARY_TARGET" >&2
    exit 86
  fi
  cargo rustc --manifest-path "$REPO_ROOT/Cargo.toml" --locked -p weiyi-ffi --lib --crate-type staticlib --target "$SECONDARY_TARGET" --profile "$PROFILE"
  xcrun lipo -create "$PRIMARY_LIB" "$CARGO_TARGET_DIR/$SECONDARY_TARGET/$PROFILE_DIR/libweiyi_ffi.a" -output "$FINAL_LIB"
else
  cp "$PRIMARY_LIB" "$FINAL_LIB"
fi
echo "[openchat-ios] Rust static library: $FINAL_LIB"
