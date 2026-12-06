# OpenChat 双节点 HTTPS 独立 Relay 部署指南

本目录提供 OpenChat 独立 Rust Relay 进程（`weiyi-relay`）的完整生产与自托管部署包，默认面向**双独立节点（N1 / N2）**与 **1 vCPU / 512 MiB** 轻量服务器基线设计。

## 1. 目录清单

| 路径 | 用途 |
| --- | --- |
| `Dockerfile` | 多阶段非 root（UID 10001）只读根文件系统友好容器镜像 |
| `docker-compose.yml` | 双独立驿站节点 N1（8443）与 N2（8444）编排，含 1 vCPU / 512 MiB 硬限制 |
| `config/relay-n1.toml` / `relay-n2.toml` | N1、N2 独立配置文件模板 |
| `systemd/weiyi-relay@.service` | 裸机 / VPS systemd 模板单元（支持 `weiyi-relay@n1` 与 `weiyi-relay@n2`） |
| `tls/generate-dev-certs.sh` | 本地/内网联调用自签名 CA 与 N1/N2 SAN 证书签发脚本 |
| `tls/README-tls.md` | 生产 Let's Encrypt / ACME 证书签发与零中断轮换指南 |
| `scripts/self-check.sh` | 公网/HTTPS 可达性、TLS 有效期、`/v1/health` 与鉴权边界自检脚本 |
| `scripts/run-bench.sh` | 1 vCPU / 512 MiB 容量与稳态压测脚本 |
| `scripts/rollback.sh` | 支持 Docker Compose 与 systemd 的单节点安全版本回滚脚本 |
| `HOME_PRIVATE_NETWORK.md` | 家庭宽带/私网环境自托管网络打通说明与边界 |
| `ROLLBACK.md` | 版本升级与回退/回滚标准作业程序（SOP） |
| `CAPACITY_BENCHMARK.md` | 容量压测指标、30 分钟稳态门槛与调优指南 |

## 2. 核心隐私与运维铁律

### 2.1 无默认备份卷策略（严禁对暂存队列开启自动快照）
- 驿站仅用于暂存**最多 7 天**的不透明密文信封与不含正文的短期防复活墓碑（SQLite WAL + `synchronous=FULL` + `secure_delete=ON`）。
- 无论使用 Docker 命名卷（`relay_n1_data`、`relay_n2_data`）还是 systemd 本地目录（`/var/lib/weiyi-relay/%i`），**严禁**对其启用云盘定时快照、对象存储增量备份或异地磁盘复制。
- 原因：若暂存卷被快照保留超过 7 天，已签收删除或到期的密文将违背“7 天后节点物理删除”的隐私承诺。需备份的仅是配置模板与密钥管理台账（密钥应保存在独立离线密码管理器或 KMS 中）。

### 2.2 双节点完全隔离（N1 与 N2 不可共享任何状态）
- 建议将 N1 与 N2 部署在**不同运营商、不同可用区或不同物理主机**，并各自拥有独立的：
  - `relay_id`（例如 `relay-n1-primary` 与 `relay-n2-standby`）
  - 32 字节签名密钥（`WEIYI_RELAY_SIGNING_KEY_HEX`，严禁两节点复用同一密钥，保证 N1 签发的 `ack_token` 与能力令牌绝不能在 N2 通过校验）
  - 独立的本地 SQLite 数据卷与独立的 HTTPS TLS 证书
- 关闭任何官方推荐节点后，仅使用两台自托管 N1/N2 节点即可完成加友、单聊、群聊与离线补收。

### 2.3 日志脱敏原则
- 驿站默认输出结构化日志，仅包含：HTTP 方法、路由模板（如 `/v1/envelopes`）、状态码、结构化 `error_code` 与耗时毫秒数。
- **绝不输出**：密文、明文、来源 IP、`Authorization` 令牌、`mailbox_handle`、`delivery_id` 或推送令牌。若前端挂有反向代理（如 Nginx/Caddy），请同时关闭代理层的访问日志客户端 IP 落盘（或关闭 `access_log`）。

### 2.4 主机时钟同步（防 `clock_untrusted` 拒收）
- 驿站启动与每次请求均校验本地 UTC 时钟健康状态；请务必在宿主机启用 `chrony` 或 `systemd-timesyncd`，确保与可靠 NTP 源持续同步。

## 3. 快速部署（Docker Compose 双节点）

```bash
# 1) 生成 N1 / N2 各自独立的 32 字节密钥（构建或使用预编译二进制）
CARGO_TARGET_DIR=/tmp/weiyi-cargo-target cargo run --manifest-path crates/weiyi-relay/Cargo.toml -- gen-secret
CARGO_TARGET_DIR=/tmp/weiyi-cargo-target cargo run --manifest-path crates/weiyi-relay/Cargo.toml -- gen-secret

# 2) 写入 deploy/.env（权限 0600，切勿提交到 git）
cat > deploy/.env <<'EOF'
WEIYI_RELAY_VERSION=0.1.0
RELAY_N1_ID=relay-n1-primary
RELAY_N1_SIGNING_KEY_HEX=<替换为第一条32字节十六进制密钥>
RELAY_N2_ID=relay-n2-standby
RELAY_N2_SIGNING_KEY_HEX=<替换为第二条32字节十六进制密钥>
EOF
chmod 600 deploy/.env

# 3) 本地联调可先生成测试证书；公网请按 deploy/tls/README-tls.md 放入真实证书
./deploy/tls/generate-dev-certs.sh

# 4) 启动双节点并校验
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --build
./deploy/scripts/self-check.sh https://127.0.0.1:8443 --ca-cert deploy/tls/certs/ca-cert.pem
./deploy/scripts/self-check.sh https://127.0.0.1:8444 --ca-cert deploy/tls/certs/ca-cert.pem
```

## 4. 裸机 / VPS systemd 部署步骤

### 给测试设备签发收件权限

在手机上先创建本机身份，向自托管节点的管理员私下提供设备 ID。管理员在各自 Linux 节点上，用与服务相同的配置、同一套受保护的环境变量执行以下命令。仅在私有、非同步目录中操作：

```sh
weiyi-relay provision-device --config /etc/weiyi-relay/relay-n1.toml \
  --base-url https://n1.example.org --device-id "$DEVICE_ID" \
  --output ./n1.weiyi-provision.json
```

另一节点单独签发自己的配置。将每份 JSON 私下交付给对应设备，在「我 → 驿站」导入；不要发送给好友当作加友口令。此文件包含收取和清理信箱的权限，不应发到群里、工单、日志或云盘。签发工具不会改动已有文件，节点签名主密钥也不会进入设备。手机展示给好友的是另一份短时邀请，只含受限的临时写入权。

默认永久信箱令牌有效期 90 天（不改变信封的 7 天上限）；每站每份配置另含 8 个独立临时信箱。临时权限最长 7 天、每个只可写一封。每次创建邀请会从各启用节点取一个名额；重启不会丢失剩余名额，重复导入用过的配置不会恢复名额。续签时使用 `--mailbox-handle` 保留原永久信箱，并签发新的临时信箱。未提供节点密钥或提供全零值，启动、验配置与签发均应失败。

```bash
# 1) 创建无登录系统账号与隔离目录
sudo useradd --system --home-dir /nonexistent --shell /usr/sbin/nologin weiyi
sudo mkdir -p /usr/local/lib/weiyi-relay/releases/0.1.0 /etc/weiyi-relay/tls /var/lib/weiyi-relay/n1 /var/lib/weiyi-relay/n2
sudo chown -R weiyi:weiyi /var/lib/weiyi-relay /etc/weiyi-relay/tls

# 2) 安装二进制并建立版本化 current 链接
sudo install -m 0755 /tmp/weiyi-cargo-target/release/weiyi-relay /usr/local/lib/weiyi-relay/releases/0.1.0/weiyi-relay
sudo ln -sfn /usr/local/lib/weiyi-relay/releases/0.1.0 /usr/local/lib/weiyi-relay/current

# 3) 拷贝配置、证书与 0600 密钥环境变量文件
sudo install -m 0644 deploy/config/relay-n1.toml /etc/weiyi-relay/relay-n1.toml
sudo install -m 0644 deploy/config/relay-n2.toml /etc/weiyi-relay/relay-n2.toml
sudo install -m 0644 deploy/systemd/weiyi-relay@.service /etc/systemd/system/weiyi-relay@.service
# 分别创建 /etc/weiyi-relay/n1.env 与 /etc/weiyi-relay/n2.env（chmod 600，属主 root:weiyi）

# 4) 启动并执行公网可达性自检
sudo systemctl daemon-reload
sudo systemctl enable --now weiyi-relay@n1 weiyi-relay@n2
./deploy/scripts/self-check.sh https://n1.relay.example.com:8443
./deploy/scripts/self-check.sh https://n2.relay.example.com:8444
```
