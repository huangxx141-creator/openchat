#!/usr/bin/env bash
# OpenChat 驿站单节点安全版本回滚脚本（支持 docker-compose 与 systemd）。
#
# 安全原则：
# - 始终先滚动回滚单个节点（例如先 n1），通过 self-check.sh 校验后再处理另一节点（n2），
#   保证双节点冗余期间客户端聊天不中断。
# - 回滚前向进程发送 SIGTERM 以触发 SQLite WAL TRUNCATE checkpoint，确保未到期密文队列完整。
# - 绝不把暂存密文队列复制到云端备份目录，仅记录版本与配置元数据。
#
# 用法：
#   ./deploy/scripts/rollback.sh docker relay-n1 0.1.0 https://127.0.0.1:8443 [--ca-cert ...]
#   ./deploy/scripts/rollback.sh systemd n1 0.1.0 https://127.0.0.1:8443 [--ca-cert ...]

set -euo pipefail

if [[ $# -lt 4 ]]; then
  echo "用法: $0 <docker|systemd> <SERVICE_OR_INSTANCE> <TARGET_VERSION> <HEALTH_BASE_URL> [self-check extra args...]" >&2
  exit 2
fi

MODE="$1"
TARGET="$2"
TARGET_VERSION="$3"
HEALTH_URL="$4"
shift 4
SELF_CHECK_ARGS=("$@")

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
DEPLOY_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

echo "[weiyi-rollback] 模式=${MODE}, 节点=${TARGET}, 目标版本=${TARGET_VERSION}"

case "${MODE}" in
  docker)
    echo "[weiyi-rollback] 优雅停止容器 ${TARGET}（允许 WAL checkpoint 完成）..."
    docker compose -f "${DEPLOY_DIR}/docker-compose.yml" stop -t 15 "${TARGET}"

    echo "[weiyi-rollback] 切换镜像标签 WEIYI_RELAY_VERSION=${TARGET_VERSION} 并启动 ${TARGET}..."
    WEIYI_RELAY_VERSION="${TARGET_VERSION}" \
      docker compose -f "${DEPLOY_DIR}/docker-compose.yml" up -d --no-build "${TARGET}"
    ;;

  systemd)
    TARGET_DIR="/usr/local/lib/weiyi-relay/releases/${TARGET_VERSION}"
    CURRENT_LINK="/usr/local/lib/weiyi-relay/current"
    if [[ ! -x "${TARGET_DIR}/weiyi-relay" ]]; then
      echo "失败: 目标版本二进制不存在或不可执行: ${TARGET_DIR}/weiyi-relay" >&2
      exit 1
    fi
    echo "[weiyi-rollback] 优雅停止 systemd 服务 weiyi-relay@${TARGET}..."
    sudo systemctl stop "weiyi-relay@${TARGET}"
    echo "[weiyi-rollback] 原子切换符号链接 ${CURRENT_LINK} -> ${TARGET_DIR}..."
    sudo ln -sfn "${TARGET_DIR}" "${CURRENT_LINK}"
    echo "[weiyi-rollback] 启动 weiyi-relay@${TARGET}..."
    sudo systemctl start "weiyi-relay@${TARGET}"
    ;;

  *)
    echo "未知部署模式: ${MODE}（仅支持 docker 或 systemd）" >&2
    exit 2
    ;;
esac

echo "[weiyi-rollback] 等待节点就绪并执行协议/TLS 自检..."
sleep 2
"${SCRIPT_DIR}/self-check.sh" "${HEALTH_URL}" "${SELF_CHECK_ARGS[@]}"
echo "[weiyi-rollback] 节点 ${TARGET} 已安全回滚至 ${TARGET_VERSION} 并通过自检。"
