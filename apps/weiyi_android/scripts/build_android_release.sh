#!/usr/bin/env bash
# OpenChat（WeiYi）Android 一键构建、FFI 符号核验、测试、SHA-256 校验与许可导出脚本
# 适用环境：已安装 Flutter 3.24+、Android SDK 34+、Android NDK r26+、Rust + cargo-ndk
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${APP_DIR}/../.." && pwd)"
FFI_CRATE_DIR="${REPO_ROOT}/crates/weiyi-ffi"
FFI_HEADER="${FFI_CRATE_DIR}/include/weiyi_ffi.h"
JNILIBS_DIR="${APP_DIR}/android/app/src/main/jniLibs"
OUT_DIR="${APP_DIR}/build/release-artifacts"

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/weiyi-cargo-target-android}"

echo "==> [1/6] 检查构建前置工具链"
for cmd in cargo rustup flutter; do
  if ! command -v "${cmd}" >/dev/null 2>&1; then
    echo "错误：未找到必需命令 '${cmd}'。请先安装 Rust / Flutter 3.24+ / Android SDK 34+ / NDK r26+。" >&2
    exit 1
  fi
done

if ! cargo ndk --version >/dev/null 2>&1; then
  echo "错误：未安装 cargo-ndk。请运行：cargo install cargo-ndk" >&2
  exit 1
fi

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  echo "错误：未设置 ANDROID_NDK_HOME（需要 Android NDK r26+）。" >&2
  exit 1
fi

for target in aarch64-linux-android armv7-linux-androideabi x86_64-linux-android; do
  if ! rustup target list --installed | grep -qx "${target}"; then
    echo "错误：Rust 尚未安装目标 '${target}'。请运行：rustup target add ${target}" >&2
    exit 1
  fi
done

echo "==> [2/6] 使用 cargo-ndk 编译 Rust libweiyi_ffi.so (arm64-v8a + armeabi-v7a + x86_64)"
mkdir -p "${JNILIBS_DIR}" "${OUT_DIR}"
(
  cd "${REPO_ROOT}"
  cargo ndk \
    -t arm64-v8a \
    -t armeabi-v7a \
    -t x86_64 \
    --platform 26 \
    -o "${JNILIBS_DIR}" \
    build --manifest-path "${FFI_CRATE_DIR}/Cargo.toml" --release
)

echo "==> [3/6] 校验 libweiyi_ffi.so 导出符号与 ${FFI_HEADER} 一致"
REQUIRED_SYMBOLS=(
  "weiyi_ffi_version"
  "weiyi_core_init"
  "weiyi_core_dispatch_json"
  "weiyi_core_poll_events_json"
  "weiyi_core_free_string"
  "weiyi_core_shutdown"
)

for abi in arm64-v8a armeabi-v7a x86_64; do
  SO_FILE="${JNILIBS_DIR}/${abi}/libweiyi_ffi.so"
  if [[ ! -f "${SO_FILE}" ]]; then
    echo "错误：缺少编译产物 ${SO_FILE}" >&2
    exit 1
  fi
  if command -v llvm-nm >/dev/null 2>&1; then
    SYM_DUMP="$(llvm-nm -D --defined-only "${SO_FILE}")"
  elif command -v nm >/dev/null 2>&1; then
    SYM_DUMP="$(nm -D --defined-only "${SO_FILE}")"
  else
    echo "提示：未找到 nm/llvm-nm，跳过导出符号检查。" >&2
    SYM_DUMP=""
  fi
  if [[ -n "${SYM_DUMP}" ]]; then
    for sym in "${REQUIRED_SYMBOLS[@]}"; do
      if ! grep -qw "${sym}" <<<"${SYM_DUMP}"; then
        echo "错误：${SO_FILE} 缺少必需导出符号 '${sym}'" >&2
        exit 1
      fi
    done
    echo "  [OK] ${abi}/libweiyi_ffi.so 全部 6 个 C-ABI 符号验证通过"
  fi
done

echo "==> [4/6] 运行 Flutter 依赖拉取、静态分析与 Widget/单元测试"
(
  cd "${APP_DIR}"
  flutter pub get
  flutter analyze
  flutter test
)

echo "==> [5/6] 打包 Flutter Android Release APK (arm64-v8a + armeabi-v7a + x86_64)"
(
  cd "${APP_DIR}"
  flutter build apk --release --target-platform android-arm64,android-arm,android-x64
)

APK_PATH="${APP_DIR}/build/app/outputs/flutter-apk/app-release.apk"
if [[ ! -f "${APK_PATH}" ]]; then
  echo "错误：未找到构建产物 ${APK_PATH}" >&2
  exit 1
fi

echo "==> [6/6] 计算 SHA-256 校验和并导出依赖许可清单"
HASH_CMD="shasum -a 256"
if command -v sha256sum >/dev/null 2>&1; then
  HASH_CMD="sha256sum"
fi

{
  ${HASH_CMD} "${APK_PATH}"
  ${HASH_CMD} "${JNILIBS_DIR}/arm64-v8a/libweiyi_ffi.so"
  ${HASH_CMD} "${JNILIBS_DIR}/armeabi-v7a/libweiyi_ffi.so"
  ${HASH_CMD} "${JNILIBS_DIR}/x86_64/libweiyi_ffi.so"
} > "${OUT_DIR}/release-checksums.sha256"

{
  echo "# OpenChat Android 客户端与 Rust FFI 依赖清单（自动导出）"
  echo "# 生成时间：$(date -u +"%Y-%m-%dT%H:%M:%SZ")"
  echo ""
  echo "## Flutter / Dart 依赖（flutter pub deps --style=list）"
  (cd "${APP_DIR}" && flutter pub deps --style=list)
  echo ""
  echo "## Rust FFI 依赖许可摘要（cargo metadata）"
  python3 - "${FFI_CRATE_DIR}/Cargo.toml" <<'PYEOF'
import json, subprocess, sys
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--manifest-path", sys.argv[1]],
    text=True,
))
pkgs = sorted(meta["packages"], key=lambda p: (p["name"], p["version"]))
for p in pkgs:
    print(f"- {p['name']} {p['version']} | license={p.get('license') or 'UNKNOWN'}")
PYEOF
} > "${OUT_DIR}/dependency-licenses.txt"

echo "构建完成："
echo "  APK:      ${APK_PATH}"
echo "  SHA-256:  ${OUT_DIR}/release-checksums.sha256"
echo "  Licenses: ${OUT_DIR}/dependency-licenses.txt"
