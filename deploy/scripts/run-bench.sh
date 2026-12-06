#!/usr/bin/env bash
# OpenChat 驿站容量与稳态压测运行脚本（面向 1 vCPU / 512 MiB 目标规格）。
#
# 模式说明：
#   1) 快速开发冒烟（默认 15 秒）：
#      ./deploy/scripts/run-bench.sh --duration-secs 15 --workers 8
#   2) 标称 100 并发 / 10 封/秒 / 1 KiB 稳态评估（180 秒抽样或 1800 秒 30 分钟正式门槛）：
#      ./deploy/scripts/run-bench.sh --duration-secs 1800 --workers 100 --mailboxes 100 --target-rate-per-sec 10 --payload-bytes 1024
#   3) 针对已部署的外部 HTTPS 节点压测：
#      ./deploy/scripts/run-bench.sh --url https://127.0.0.1:8443 --relay-id relay-n1-primary \
#        --signing-key-hex "$RELAY_N1_SIGNING_KEY_HEX" --ca-cert ./deploy/tls/certs/ca-cert.pem \
#        --duration-secs 1800 --workers 100 --mailboxes 100 --target-rate-per-sec 10 --payload-bytes 1024
#   4) 通过远端构建主机执行（配合 scripts/remote-cargo.sh）：
#      WEIYI_USE_REMOTE_CARGO=1 ./deploy/scripts/run-bench.sh --duration-secs 180 --workers 100 --mailboxes 100 --target-rate-per-sec 10 --payload-bytes 1024

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"

if [[ "${WEIYI_USE_REMOTE_CARGO:-0}" == "1" ]]; then
  echo "[weiyi-bench] 通过 scripts/remote-cargo.sh 委托远端构建主机执行压测..."
  exec "${REPO_ROOT}/scripts/remote-cargo.sh" relay run \
    --manifest-path crates/weiyi-relay/Cargo.toml \
    --release --bin weiyi-relay -- bench "$@"
fi

if [[ -n "${WEIYI_RELAY_BIN:-}" && -x "${WEIYI_RELAY_BIN}" ]]; then
  echo "[weiyi-bench] 使用指定二进制: ${WEIYI_RELAY_BIN}"
  exec "${WEIYI_RELAY_BIN}" bench "$@"
fi

if [[ -x "/usr/local/lib/weiyi-relay/current/weiyi-relay" ]]; then
  echo "[weiyi-bench] 使用已安装生产二进制: /usr/local/lib/weiyi-relay/current/weiyi-relay"
  exec /usr/local/lib/weiyi-relay/current/weiyi-relay bench "$@"
fi

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/weiyi-cargo-target}"
echo "[weiyi-bench] 构建 release 驿站二进制（CARGO_TARGET_DIR=${CARGO_TARGET_DIR}）..."
cargo build \
  --manifest-path "${REPO_ROOT}/crates/weiyi-relay/Cargo.toml" \
  --release \
  --bin weiyi-relay

BIN="${CARGO_TARGET_DIR}/release/weiyi-relay"
echo "[weiyi-bench] 执行压测: ${BIN} bench $*"
exec "${BIN}" bench "$@"
