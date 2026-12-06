# OpenChat Relay 版本升级与回滚标准作业程序（SOP）

本文档定义 `weiyi-relay` 在生产双节点（N1 / N2）上的升级与紧急回退/回滚流程，确保任意节点回滚期间客户端消息收发不中断、已接纳未到期密文不丢失且不突破 7 天删除上限。

## 1. 变更与回滚前提

1. **不可变版本制品**：每次发布必须使用固定版本号标签（如 `weiyi-relay:0.1.0`、`weiyi-relay:0.1.1`），严禁在生产配置中使用 `:latest`。
2. **双节点滚动顺序**：升级与回滚一律遵循 **先 N2（备站）→ 自检通过 → 再 N1（主站）→ 自检通过** 的单节点滚动顺序，保证任意时刻至少有一座健康节点在线服务。
3. **Schema 兼容策略**：
   - SQLite `relay_meta` 表记录 `schema_version`（首版为 `1`）。
   - 同主版本小迭代（`schema_version == 1`）支持原地无损回滚：停机 `SIGTERM` 会自动执行 `PRAGMA wal_checkpoint(TRUNCATE)` 将 WAL 刷回主库文件，旧版本二进制可直接打开同一 `relay.db` 继续服务。
   - 若未来出现破坏性 Schema 变更（`schema_version` 递增），回滚旧版本前严禁硬挂载高版本库；此时应先确认另一节点健康运行，再清空本节点本地队列目录（因其仅存可被双站冗余与客户端重传兜底的 7 天内暂存副本）后以旧版本冷启。
4. **密钥轮换回滚注意**：
   - 如本次变更同时触发了能力令牌密钥轮换（例如从 `key_version = 1` 轮换到 `2`），回滚前务必确认 `WEIYI_RELAY_PREVIOUS_KEYS` 仍保留过渡期双版本密钥，直至客户端签名路由全部刷新完成。

## 2. 一键执行回滚（推荐）

### 2.1 Docker Compose 模式

```bash
# 第一步：先回滚 N2 至上一个已验证版本（示例：0.1.0）
./deploy/scripts/rollback.sh docker relay-n2 0.1.0 https://n2.relay.example.com:8444

# 第二步：确认 N2 自检通过且 /v1/health 无异常后，再回滚 N1
./deploy/scripts/rollback.sh docker relay-n1 0.1.0 https://n1.relay.example.com:8443
```

### 2.2 systemd 裸机模式

```bash
# 确认目标历史二进制仍位于 /usr/local/lib/weiyi-relay/releases/<VERSION>/weiyi-relay
ls -l /usr/local/lib/weiyi-relay/releases/

# 第一步：滚动回滚 n2
./deploy/scripts/rollback.sh systemd n2 0.1.0 https://n2.relay.example.com:8444

# 第二步：滚动回滚 n1
./deploy/scripts/rollback.sh systemd n1 0.1.0 https://n1.relay.example.com:8443
```

## 3. 回滚后验收清单

回滚完成后必须逐项核验：
1. `./deploy/scripts/self-check.sh <N1_URL>` 与 `<N2_URL>` 退出码均为 `0`。
2. `/v1/health` 返回：
   - `status == "ok"`
   - `clock_health == "healthy"`
   - `reclaim_lag_ms` 保持低位（通常 `< 60_000` ms）
   - `quota_high_watermark_active == false`
3. 核查服务日志（`docker logs weiyi-relay-n1 --tail 50` 或 `journalctl -u weiyi-relay@n1 -n 50`）：无 SQLite 锁错误、无 `RelayIdMismatch`、无任何敏感明文/令牌/IP 字段泄露。
4. 核查内存占用：`docker stats --no-stream` 或 `systemctl status weiyi-relay@n1` 显示 RSS 稳定远低于 `512 MiB`。

## 4. 极端故障：单节点数据盘损坏恢复

由于双节点互为冗余且客户端拥有本地加密发件箱（Outbox 7 天内自动重传）与本地消息历史，单节点磁盘损坏时：
1. 挂载新本地无备份卷，保持原 `relay_id` 与该节点原签名密钥不变（或通过客户端签名路由更新发布新节点地址与新能力令牌）。
2. 启动新实例并运行 `self-check.sh`。
3. 无需从任何历史云备份恢复密文队列（也禁止存在此类备份）。
