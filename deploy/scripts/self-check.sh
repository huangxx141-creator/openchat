#!/usr/bin/env bash
# OpenChat 驿站公网/HTTPS 可达性、TLS 证书与协议边界自检脚本。
#
# 用法：
#   ./deploy/scripts/self-check.sh https://n1.relay.example.com:8443
#   ./deploy/scripts/self-check.sh https://127.0.0.1:8443 --ca-cert ./deploy/tls/certs/ca-cert.pem

set -euo pipefail

if [[ $# -lt 1 ]]; then
  echo "用法: $0 <BASE_URL> [--ca-cert <CA_PEM_PATH>] [--min-cert-days <DAYS>]" >&2
  exit 2
fi

BASE_URL="${1%/}"
shift

CA_CERT=""
MIN_CERT_DAYS=14

while [[ $# -gt 0 ]]; do
  case "$1" in
    --ca-cert)
      CA_CERT="$2"
      shift 2
      ;;
    --min-cert-days)
      MIN_CERT_DAYS="$2"
      shift 2
      ;;
    *)
      echo "未知参数: $1" >&2
      exit 2
      ;;
  esac
done

CURL_ARGS=(--silent --show-error --max-time 10)
if [[ -n "${CA_CERT}" ]]; then
  CURL_ARGS+=(--cacert "${CA_CERT}")
fi

echo "==> [1/4] 检查健康端点 GET ${BASE_URL}/v1/health"
HEALTH_TMP="$(mktemp)"
trap 'rm -f "${HEALTH_TMP}"' EXIT

HEALTH_CODE="$(curl "${CURL_ARGS[@]}" -o "${HEALTH_TMP}" -w '%{http_code}' "${BASE_URL}/v1/health")"
if [[ "${HEALTH_CODE}" != "200" ]]; then
  echo "失败: /v1/health 返回 HTTP ${HEALTH_CODE}" >&2
  cat "${HEALTH_TMP}" >&2
  exit 1
fi

HEALTH_BODY="$(cat "${HEALTH_TMP}")"
echo "健康响应: ${HEALTH_BODY}"

# 检查必须字段与健康状态，并确认响应中不包含敏感键名
python3 - "${HEALTH_TMP}" <<'PY'
import json, sys

with open(sys.argv[1], "r", encoding="utf-8") as f:
    data = json.load(f)

required = [
    "status", "version", "relay_id", "server_time_ms",
    "clock_health", "queued_envelopes", "queued_bytes",
    "rejected_total", "reclaim_lag_ms", "quota_high_watermark_active"
]
missing = [k for k in required if k not in data]
if missing:
    raise SystemExit(f"健康响应缺少必要字段: {missing}")

forbidden = ["mailbox_handle", "mailboxes", "ip", "client_ip", "push_token", "ciphertext", "user_id"]
leaked = [k for k in forbidden if k in data]
if leaked:
    raise SystemExit(f"健康响应存在禁止泄露字段: {leaked}")

if data["clock_health"] != "healthy":
    raise SystemExit(f"节点本地时钟不可信: clock_health={data['clock_health']}")

if data["status"] not in ("ok", "degraded"):
    raise SystemExit(f"节点健康状态异常: status={data['status']}")

print(f"OK: relay_id={data['relay_id']}, status={data['status']}, queued={data['queued_envelopes']}, reclaim_lag_ms={data['reclaim_lag_ms']}")
PY

echo "==> [2/4] 检查未鉴权 GET /v1/inbox 是否统一 401 拒绝（不泄露信箱存在性）"
INBOX_CODE="$(curl "${CURL_ARGS[@]}" -o /dev/null -w '%{http_code}' "${BASE_URL}/v1/inbox?cursor=0&limit=10")"
if [[ "${INBOX_CODE}" != "401" ]]; then
  echo "失败: 未鉴权 /v1/inbox 期望 401，实际 ${INBOX_CODE}" >&2
  exit 1
fi
echo "OK: 未鉴权 /v1/inbox 返回 401"

echo "==> [3/4] 检查伪造凭据 POST /v1/receipts 是否拒绝"
RECEIPT_CODE="$(curl "${CURL_ARGS[@]}" -X POST \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer wycap1.invalid.invalid" \
  -d '{"version":1,"relay_id":"invalid-relay","mailbox_handle":"mb_invalid_0001","delivery_id":"del_invalid_0001","ack_token":"wyack1.1.invalid"}' \
  -o /dev/null -w '%{http_code}' "${BASE_URL}/v1/receipts")"
if [[ "${RECEIPT_CODE}" != "401" && "${RECEIPT_CODE}" != "403" ]]; then
  echo "失败: 伪造凭据 /v1/receipts 期望 401/403，实际 ${RECEIPT_CODE}" >&2
  exit 1
fi
echo "OK: 伪造凭据 /v1/receipts 返回 ${RECEIPT_CODE}"

echo "==> [4/4] 检查 HTTPS TLS 证书有效期（仅 https://）"
if [[ "${BASE_URL}" == https://* ]]; then
  HOST_PORT="${BASE_URL#https://}"
  HOST_PORT="${HOST_PORT%%/*}"
  HOST="${HOST_PORT%%:*}"
  PORT="${HOST_PORT##*:}"
  if [[ "${HOST}" == "${PORT}" ]]; then
    PORT="443"
  fi
  MIN_SECS=$((MIN_CERT_DAYS * 86400))
  if ! openssl s_client -connect "${HOST}:${PORT}" -servername "${HOST}" </dev/null 2>/dev/null \
    | openssl x509 -noout -checkend "${MIN_SECS}"; then
    echo "警告/失败: 证书将在 ${MIN_CERT_DAYS} 天内过期或握手失败 (${HOST}:${PORT})" >&2
    exit 1
  fi
  echo "OK: TLS 证书有效且剩余有效期 >= ${MIN_CERT_DAYS} 天"
else
  echo "提示: 当前目标为非 HTTPS 地址，跳过 TLS 证书有效期核查（生产环境必须启用 HTTPS）。"
fi

echo "==> 自检全部通过: ${BASE_URL}"
