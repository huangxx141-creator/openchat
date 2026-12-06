#!/usr/bin/env bash
# 生成本地/内网联调用自签名 CA 及双节点（N1 / N2）TLS 证书（含 SAN）。
# 生产公网环境请使用 Let's Encrypt / ACME 证书，切勿在公网使用本脚本生成的自签名证书。

set -euo pipefail

OUT_DIR="${1:-$(cd "$(dirname "$0")" && pwd)/certs}"
DAYS="${DAYS:-365}"
EXTRA_N1_SAN="${EXTRA_N1_SAN:-}"
EXTRA_N2_SAN="${EXTRA_N2_SAN:-}"

mkdir -p "${OUT_DIR}"
chmod 700 "${OUT_DIR}"

echo "[weiyi-tls] 目标输出目录: ${OUT_DIR}"

# 1. 生成本地开发 CA
openssl ecparam -name prime256v1 -genkey -noout -out "${OUT_DIR}/ca-key.pem"
chmod 600 "${OUT_DIR}/ca-key.pem"
openssl req -x509 -new -nodes \
  -key "${OUT_DIR}/ca-key.pem" \
  -sha256 -days "${DAYS}" \
  -subj "/CN=WeiYi Local Dev Relay CA" \
  -out "${OUT_DIR}/ca-cert.pem"

issue_node_cert() {
  local node="$1"
  local cn="$2"
  local san="$3"

  local key_file="${OUT_DIR}/${node}-privkey.pem"
  local csr_file="${OUT_DIR}/${node}.csr"
  local ext_file="${OUT_DIR}/${node}.ext"
  local cert_file="${OUT_DIR}/${node}-cert.pem"
  local fullchain_file="${OUT_DIR}/${node}-fullchain.pem"

  openssl ecparam -name prime256v1 -genkey -noout -out "${key_file}"
  chmod 600 "${key_file}"

  openssl req -new \
    -key "${key_file}" \
    -subj "/CN=${cn}" \
    -out "${csr_file}"

  cat > "${ext_file}" <<EOF
authorityKeyIdentifier=keyid,issuer
basicConstraints=CA:FALSE
keyUsage = digitalSignature, keyEncipherment
extendedKeyUsage = serverAuth
subjectAltName = ${san}
EOF

  openssl x509 -req \
    -in "${csr_file}" \
    -CA "${OUT_DIR}/ca-cert.pem" \
    -CAkey "${OUT_DIR}/ca-key.pem" \
    -CAcreateserial \
    -out "${cert_file}" \
    -days "${DAYS}" \
    -sha256 \
    -extfile "${ext_file}"

  cat "${cert_file}" "${OUT_DIR}/ca-cert.pem" > "${fullchain_file}"
  rm -f "${csr_file}" "${ext_file}" "${cert_file}"
  echo "[weiyi-tls] 已签发 ${node}: ${fullchain_file}"
}

N1_SAN="DNS:localhost,DNS:relay-n1,IP:127.0.0.1"
if [[ -n "${EXTRA_N1_SAN}" ]]; then
  N1_SAN="${N1_SAN},${EXTRA_N1_SAN}"
fi

N2_SAN="DNS:localhost,DNS:relay-n2,IP:127.0.0.1"
if [[ -n "${EXTRA_N2_SAN}" ]]; then
  N2_SAN="${N2_SAN},${EXTRA_N2_SAN}"
fi

issue_node_cert "n1" "relay-n1.local" "${N1_SAN}"
issue_node_cert "n2" "relay-n2.local" "${N2_SAN}"

rm -f "${OUT_DIR}/ca-cert.srl"
echo "[weiyi-tls] 完成。客户端测试时请仅信任 ${OUT_DIR}/ca-cert.pem。"
