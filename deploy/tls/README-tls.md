# OpenChat Relay TLS 证书配置与轮换指南

## 1. 传输加密硬要求

- 生产环境下的 N1 与 N2 驿站**必须**通过 HTTPS（TLS 1.2+ / 优先 TLS 1.3）对外提供服务。
- `weiyi-relay` 原生集成 `rustls`（`ring` 后端），支持 ALPN `h2` / `http/1.1`，可直接加载标准 PEM 证书链与私钥，无需额外反向代理即可安全终止 TLS。
- 本地联调/测试可使用纯 HTTP 回环或 `generate-dev-certs.sh` 签发的自签名 CA；**严禁**在公网明文 HTTP 暴露 `/v1/*` 端点。

## 2. 生产证书获取（Let's Encrypt / Certbot 示例）

假设主站域名为 `n1.relay.example.com`，备站域名为 `n2.relay.example.com`：

```bash
# 在各自节点主机签发 ECDSA 证书
sudo certbot certonly --standalone \
  --key-type ecdsa --elliptic-curve secp256r1 \
  -d n1.relay.example.com \
  --deploy-hook "/usr/local/bin/weiyi-tls-sync.sh n1"
```

同步脚本 `/usr/local/bin/weiyi-tls-sync.sh` 示例（保证仅 `weiyi` 账户可读私钥）：

```bash
#!/usr/bin/env bash
set -euo pipefail
NODE="$1"
DOMAIN="${NODE}.relay.example.com"
install -o weiyi -g weiyi -m 0644 "/etc/letsencrypt/live/${DOMAIN}/fullchain.pem" "/etc/weiyi-relay/tls/${NODE}-fullchain.pem"
install -o weiyi -g weiyi -m 0600 "/etc/letsencrypt/live/${DOMAIN}/privkey.pem"   "/etc/weiyi-relay/tls/${NODE}-privkey.pem"
systemctl restart "weiyi-relay@${NODE}"
```

> 双节点轮流重启（先 N1 自检通过后再重启 N2），客户端具备双站冗余，证书续期重启期间聊天不中断。

## 3. TLS 握手与证书到期核查

```bash
# 验证 TLS 1.3 与证书链到期时间
openssl s_client -connect n1.relay.example.com:8443 -servername n1.relay.example.com </dev/null 2>/dev/null \
  | openssl x509 -noout -subject -issuer -dates

# 运行完整公网可达性与协议自检
./deploy/scripts/self-check.sh https://n1.relay.example.com:8443
```
