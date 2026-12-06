# OpenChat Relay 1 vCPU / 512 MiB 容量压测指南

本文档说明如何针对 OpenChat Relay 目标运行基线（**1 vCPU / 512 MiB RAM**）开展并发读写清理压测，并如实区分开发短时冒烟压测与正式 30 分钟稳态验收门槛。

## 1. 压测目标与验收指标

单节点 `weiyi-relay` 在 `1 vCPU / 512 MiB` 资源约束下需采集以下真实指标：
- **工作负载**：并发执行完整闭环 `POST /v1/envelopes`（1 KiB 不透明密文）→ `GET /v1/inbox` → `POST /v1/receipts`（含并发幂等重投、未清理积压与定时过期回收）。
- **核心观测项**：
  1. 吞吐量（envelopes/sec 与全流程 ops/sec）
  2. `POST /v1/envelopes`、`GET /v1/inbox`、`POST /v1/receipts` 各自 p50 / p95 / p99 延迟（ms）
  3. 进程驻留内存（Peak RSS MiB，须持续 `< 512 MiB` 且无单调泄漏趋势）
  4. 队列积压峰值（`queued_envelopes` / `queued_bytes`）
  5. 失败/拒收计数（`rejected_total`）与消息丢失数（应为 `0`）
  6. 过期回收滞后（`reclaim_lag_ms`）

## 2. 运行命令

### 2.1 本地内置短时冒烟 / 100 并发 10 封/秒稳态抽样

```bash
# 快速开发冒烟（15 秒，不限速）
./deploy/scripts/run-bench.sh \
  --duration-secs 15 \
  --workers 8 \
  --mailboxes 32 \
  --payload-bytes 1024

# 标称 100 并发 / 10 封/秒 / 1 KiB 稳态抽样（180 秒；报告中须标注未满 30 分钟门槛）
./deploy/scripts/run-bench.sh \
  --duration-secs 180 \
  --workers 100 \
  --mailboxes 100 \
  --target-rate-per-sec 10 \
  --payload-bytes 1024
```

### 2.2 针对已部署 1 vCPU / 512 MiB 容器的 30 分钟正式稳态压测

```bash
# 启动带 1 vCPU / 512m 限制的容器（docker-compose.yml 已内置 cpus: 1.0 与 mem_limit: 512m）
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d relay-n1

# 执行 30 分钟（1800 秒）连续 100 并发 / 10 封/秒稳态压测，并在独立终端记录容器内存峰值
./deploy/scripts/run-bench.sh \
  --url https://127.0.0.1:8443 \
  --relay-id "${RELAY_N1_ID:-relay-n1-primary}" \
  --signing-key-hex "${RELAY_N1_SIGNING_KEY_HEX}" \
  --ca-cert ./deploy/tls/certs/ca-cert.pem \
  --duration-secs 1800 \
  --workers 100 \
  --mailboxes 100 \
  --target-rate-per-sec 10 \
  --payload-bytes 1024
```

同步采集容器 RSS 与 CPU 峰值（另开终端）：

```bash
while true; do
  date -u +"%Y-%m-%dT%H:%M:%SZ"
  docker stats --no-stream --format "{{.Name}} cpu={{.CPUPerc}} mem={{.MemUsage}}" weiyi-relay-n1
  sleep 10
done | tee /tmp/weiyi-relay-n1-stats.log
```

## 3. 证据分级声明要求

在任何验收报告中记录驿站压测数据时，**必须明确标注**：
- 实际测试宿主机硬件/容器配额（是否施加了 `1 vCPU / 512 MiB` 限制）
- 实际压测时长（若仅执行 15 秒 / 60 秒缩短版回归，必须明确标注与 **30 分钟标称稳态门槛** 的差异，严禁将短时压测冒充 30 分钟稳态测试）
- 总样本数、成功数、错误/拒收数、Peak RSS、队列峰值与最大 `reclaim_lag_ms`。
