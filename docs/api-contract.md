# OpenChat 传输层与内层协议契约（v1.1 冻结版）

本文档与 `crates/weiyi-protocol` 代码保持唯一事实同步。所有 HTTP 端点、字段名、错误码、能力令牌格式、7 天到期边界及内层 E2E 负载结构均以本契约与 `crates/weiyi-protocol` 单元测试为最终准绳。

## 1. 传输基线与安全原则

Rust 客户端本机视图入口，不属于驿站 HTTP API：`State::step` 接受 `{action,values}`，返回页面标题、路由及控件描述；平台只能执行已渲染的业务按钮。单个会话/消息按主键读取（`get_conversation`、`get_message`）；会话列表和消息页支持 `compact:true`，分页不预取每条消息的双站投递明细。旧 C ABI 不传该选项时保留原有返回格式。

- **协议版本**：当前固定 `version = 1`。
- **传输加密**：生产环境全部驿站强制使用 **HTTPS（TLS 1.2/1.3）**；本地集成测试仅在显式开启测试模式时允许回环地址 `http://127.0.0.1` / `http://localhost`。
- **字符编码与媒体类型**：所有 JSON 请求/响应均采用 `application/json; charset=utf-8`。
- **端点最小化**：驿站对外仅冻结暴露 **4 个公开 HTTP 端点**（严禁提供列举信箱列表、明文检索、公开用户目录或消息推送代理转发明文接口）：
  1. `POST /v1/envelopes`
  2. `GET /v1/inbox?cursor=...&limit=...`
  3. `POST /v1/receipts`
  4. `GET /v1/health`
- **外层信封最小化与 MLS 元数据边界**：
  - 外层信封严格使用 `#[serde(deny_unknown_fields)]`，仅包含 6 个字段：`version`, `delivery_id`, `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64`。
  - **绝对不包含**明文昵称、消息正文、业务消息 ID（`message_id`）或端到端送达凭证。
  - **元数据透明声明**：驿站仍可观察到 `mailbox_handle`、`payload_len`、到达/拉取时间与网络传输连接（默认日志禁止落盘 IP 与密文）。由于群消息需向多个信箱扇出，OpenChat **不宣称群关系匿名**。

---

## 2. 三权分离能力令牌与副本清理凭据

### 2.1 令牌编码格式

HTTP 认证统一通过请求头 `Authorization: Bearer <token>` 传递，能力令牌编码格式为：

```text
wycap1.<base64url_nopad(CapabilityClaims JSON)>.<base64url_nopad(HMAC-SHA256(key[key_version], "wycap1.<payload>"))>
```

### 2.2 能力声明体（`CapabilityClaims`）

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `version` | `u8` | 固定为 `1` |
| `token_id` | `string` | 令牌唯一不透明 ID（8..=128 ASCII 安全字符），用于撤销表精确吊销 |
| `key_version` | `u32` | 签发该令牌所使用的驿站密钥版本，支持 `CapabilityKeyRing` 平滑轮换与旧密钥退役 |
| `relay_id` | `string` | 绑定的目标驿站标识；用于错误驿站一律返回 `403 forbidden_scope` |
| `mailbox_handle` | `string` | 绑定的唯一信箱句柄；跨信箱使用返回 `403 forbidden_scope` |
| `device_id` | `string?` | **`Read` 与 `Ack` 强制必填**；`Write` 可选。用于防止跨设备复用 |
| `scope` | `object` | 三权分离范围枚举，见下表 |
| `issued_at_ms` | `u64` | 签发时间（UTC 毫秒），允许最大超前容忍 5 分钟 |
| `expires_at_ms` | `u64` | 令牌到期时间（UTC 毫秒），到期后返回 `410 expired` |
| `max_payload_bytes` | `usize?` | 可选更严格的每令牌单封体积上限（例如临时邀请信箱限制为 64 KiB） |

三类分离权限（`CapabilityScope`）：

| `scope` | 允许端点 | 细分约束 |
| --- | --- | --- |
| `{"scope":"read"}` | `GET /v1/inbox` | 必须绑定 `device_id` 与 `mailbox_handle`，绝不能写信或清理副本 |
| `{"scope":"write","grant":{"kind":"contact"}}` | `POST /v1/envelopes` | 已验证单聊联系人写权限 |
| `{"scope":"write","grant":{"kind":"group","group_binding_hash":"..."}}` | `POST /v1/envelopes` | 群成员写权限，绑定群摘要 |
| `{"scope":"write","grant":{"kind":"group_receipt","group_binding_hash":"..."}}` | `POST /v1/envelopes` | 定向群回执路由写权限，仅可投递至发送者群回执信箱，端侧拒绝非回执普通私信 |
| `{"scope":"write","grant":{"kind":"temp_invite","max_envelopes":1}}` | `POST /v1/envelopes` | 加友前临时邀请信箱限额写权限，超额立拒 |
| `{"scope":"ack"}` | `POST /v1/receipts` | 必须绑定 `relay_id + mailbox_handle + device_id`，且须与本副本 `ack_token` 成对通过 |

### 2.3 轮换与撤销数据结构

- **密钥轮换**：驿站持有 `CapabilityKeyRing`，签发新令牌始终用 `active_version`，验签按 `key_version` 查找历史未退役密钥；过渡期结束后调用 `retire_version` 使旧版本立即失效。内部可记录 `TokenRotationNotice`。
- **即时撤销**：撤销记录 `RevocationEntry { token_id, mailbox_handle, revoked_at_ms, expires_at_ms, reason }` 持久化在驿站数据库中，撤销原因枚举包含 `manual_revoke`, `contact_blocked`, `contact_removed`, `member_removed`, `invite_cancelled`, `invite_consumed`, `key_rotated`, `device_compromised`。被撤销的令牌验签直接拒绝（`401 unauthorized`）。

### 2.4 本节点本副本清理凭据（`ack_token`）

```text
wyack1.<key_version>.<base64url_nopad(HMAC-SHA256(key[key_version], "weiyi-replica-ack-v1\0" || relay_id || "\0" || mailbox_handle || "\0" || delivery_id || "\0" || payload_sha256_hex))>
```

- 与 `CapabilityScope::Ack`（绑定收件 `device_id`）共同组成双重绑定：即使发件方在接纳响应中看到 `ack_token`，因不持有收件方 `Ack` 能力令牌，也无法清理收件方信箱；任何将 N1 的 `ack_token` 用于 N2、将设备 A 的 `Ack` 令牌用于设备 B、或将副本 1 的 `ack_token` 用于副本 2 的调用均必须返回 `403 forbidden_scope`。

---

## 3. 7 天到期硬边界与时钟窗口规则

1. **客户端首次发件定界**：客户端在本地事务首次写入 `Outbox` 时确定固定 `expires_at_ms = created_at_ms + 7 * 86_400_000`。后续离线重试、应用重启或双站补发均**复用该固定值，绝不顺延续期**。
2. **驿站接纳计算**：
   - 先检查驿站本地 UTC 时钟：`now_ms < 1_704_067_200_000`（2024-01-01T00:00:00Z）或时钟状态被标记为 `Untrusted` → 拒绝并返回 `503 clock_untrusted` + `retry_after_secs`。
   - 若 `envelope.expires_at_ms <= accepted_at_ms` → 返回 `410 expired`。
   - 若 `envelope.expires_at_ms > accepted_at_ms + 7d + 15min`（超出合法时钟偏差窗口）→ 返回 `400 invalid_request`。
   - 否则 `effective_expires_at_ms = min(envelope.expires_at_ms, accepted_at_ms + 7d)`。
3. **读路径强过滤**：`GET /v1/inbox` 必须在查询阶段直接过滤 `effective_expires_at_ms <= now_ms` 的信封，即使后台定期回收尚未跑完，也绝不返回已到期信封。

---

## 4. 四个公开 HTTP 端点规范与 JSON 样本

### 4.1 `POST /v1/envelopes` — 持久接纳不透明密文副本

- **鉴权**：`Authorization: Bearer <Write 能力令牌>`，校验 `relay_id`、`mailbox_handle`、`WriteGrantKind` 限额及体积上限。
- **幂等、冲突与防复活语义**：
  - 首次写入 `(mailbox_handle, delivery_id)` → WAL 落盘，返回 `201 Created`（或 `200 OK`），`status = "accepted"`。
  - 同一 `(mailbox_handle, delivery_id)` 且解码密文 SHA-256 相同且未签收 → 幂等返回原接纳记录（原 `accepted_at_ms` 与原 `effective_expires_at_ms`，绝不续期），`status = "duplicate_idempotent"`。
  - 同一 `(mailbox_handle, delivery_id)` 但密文 SHA-256 不同（无论仍在队列或已有墓碑）→ 拒收返回 `409 Conflict`，`error_code = "conflict_payload"`。
  - 同一 `(mailbox_handle, delivery_id)` 已有未过期签收墓碑且密文 SHA-256 相同 → 绝不重新入队复活，返回 `200 OK`，`status = "already_acknowledged"`，`ack_token` 省略。
  - 节点达磁盘/字节高水位 → 拒收新单返回 `507 Insufficient Storage`，`error_code = "quota_exceeded"` + `retry_after_secs`，**严禁删除或覆盖既有未到期信封**。

**请求 JSON 样本**（精确 6 字段，与 `samples::sample_post_envelope_request()` 同步）：

```json
{
  "version": 1,
  "delivery_id": "dlv_01JXYZ9A8B7C6D5E4F3G2H1J",
  "mailbox_handle": "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
  "expires_at_ms": 1778198400000,
  "payload_len": 34,
  "ciphertext_b64": "b3BhcXVlLW1scy1jaXBoZXJ0ZXh0LXNhbXBsZS1ieXRlcw=="
}
```

**成功响应 JSON 样本**（与 `samples::sample_post_envelope_response()` 同步）：

```json
{
  "version": 1,
  "relay_id": "relay-selfhost-n1",
  "delivery_id": "dlv_01JXYZ9A8B7C6D5E4F3G2H1J",
  "mailbox_handle": "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
  "status": "accepted",
  "accepted_at_ms": 1777593600000,
  "effective_expires_at_ms": 1778198400000,
  "ack_token": "wyack1.1.example_hmac_tag_placeholder_for_doc"
}
```

---

### 4.2 `GET /v1/inbox?cursor=0&limit=50` — 分页拉取未过期密文副本

- **鉴权**：`Authorization: Bearer <Read 能力令牌>`（自动定位令牌绑定的 `mailbox_handle`；无权或无效令牌统一返回 401/403，不泄露信箱存在性）。
- **查询参数**：
  - `cursor`（可选 `u64`，默认 `0`）：返回 `cursor > query.cursor` 的严格单调递增序列项。
  - `limit`（可选 `u32`，默认 `50`，范围 `1..=200`，越界返 `400 invalid_request`）。
- **语义**：至少一次交付（不因拉取而删除），可重复使用旧游标重拉；读路径严格排除已到期信封与已签收副本。

**成功响应 JSON 样本**（与 `samples::sample_get_inbox_response()` 同步）：

```json
{
  "version": 1,
  "relay_id": "relay-selfhost-n1",
  "mailbox_handle": "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
  "server_time_ms": 1777593601000,
  "items": [
    {
      "cursor": 42,
      "version": 1,
      "delivery_id": "dlv_01JXYZ9A8B7C6D5E4F3G2H1J",
      "mailbox_handle": "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
      "accepted_at_ms": 1777593600000,
      "expires_at_ms": 1778198400000,
      "payload_len": 34,
      "ciphertext_b64": "b3BhcXVlLW1scy1jaXBoZXJ0ZXh0LXNhbXBsZS1ieXRlcw==",
      "ack_token": "wyack1.1.example_hmac_tag_placeholder_for_doc"
    }
  ],
  "next_cursor": 42,
  "has_more": false
}
```

---

### 4.3 `POST /v1/receipts` — 幂等清理本节点本副本

- **鉴权**：`Authorization: Bearer <Ack 能力令牌>`，强制校验：
  1. Bearer 令牌有效、未撤销、未过期、范围为 `Ack`、且 `relay_id` 与 `mailbox_handle` 与请求体及当前节点完全一致；
  2. 请求体 `ack_token` 经 `verify_replica_ack_token` 校验严格匹配本节点、本信箱、本 `delivery_id` 与原密文摘要。
- **语义**：
  - 首次清理：删除密文正文，在墓碑表写入 `(mailbox_handle, delivery_id, payload_sha256, original_expires_at_ms)`（不含密文与正文），返回 `status = "cleaned"`。
  - 重复清理（已存在对应墓碑且 `ack_token` 校验通过）：幂等返回 `status = "already_cleaned"`。

**请求 JSON 样本**（与 `samples::sample_post_receipt_request()` 同步）：

```json
{
  "version": 1,
  "relay_id": "relay-selfhost-n1",
  "mailbox_handle": "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
  "delivery_id": "dlv_01JXYZ9A8B7C6D5E4F3G2H1J",
  "ack_token": "wyack1.1.example_hmac_tag_placeholder_for_doc"
}
```

**成功响应 JSON 样本**（与 `samples::sample_post_receipt_response()` 同步）：

```json
{
  "version": 1,
  "relay_id": "relay-selfhost-n1",
  "mailbox_handle": "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
  "delivery_id": "dlv_01JXYZ9A8B7C6D5E4F3G2H1J",
  "status": "cleaned",
  "tombstone_until_ms": 1778198400000
}
```

---

### 4.4 `GET /v1/health` — 只读脱敏健康检查

- **鉴权**：公开只读，用于运维探针与客户端自托管驿站可达性自检。
- **隐私约束**：仅返回聚合统计与时钟/高水位健康态，**严禁**返回信箱句柄、用户标识、设备 ID、客户端 IP 或推送令牌。

**成功响应 JSON 样本**（与 `samples::sample_health_response()` 同步）：

```json
{
  "status": "ok",
  "version": 1,
  "relay_id": "relay-selfhost-n1",
  "server_time_ms": 1777593602000,
  "clock_health": "healthy",
  "queued_envelopes": 12,
  "queued_bytes": 18432,
  "rejected_total": 3,
  "oldest_envelope_age_ms": 45000,
  "reclaim_lag_ms": 120,
  "quota_high_watermark_active": false
}
```

---

## 5. 结构化错误契约

所有非 2xx 响应均返回 `ApiErrorResponse` JSON（不含堆栈、密文、明文或用户标识）：

| `error_code` | HTTP 状态码 | 是否可重试 | 典型触发场景 | 是否附带 `retry_after_secs` |
| --- | --- | --- | --- | --- |
| `quota_exceeded` | `507` | 是 | 节点磁盘/总字节高水位、单信箱满配额或临时邀请写入超额（绝不挤旧信） | 建议携带（如 `60`） |
| `rate_limited` | `429` | 是 | 触发节点写入或拉取速率限制 | 必须携带 |
| `conflict_payload` | `409` | 否 | 同一 `(mailbox_handle, delivery_id)` 提交了不同密文 SHA-256 | 否 |
| `unauthorized` | `401` | 否 | 缺失 Bearer 头、HMAC 签名无效、密钥版本已退役或令牌已被撤销 | 否 |
| `forbidden_scope` | `403` | 否 | Read/Write/Ack 错用、跨节点、跨信箱、跨设备或错误副本 `ack_token` | 否 |
| `expired` | `410` | 否 | 信封 `expires_at_ms <= now_ms` 或能力令牌已过期 | 否 |
| `clock_untrusted` | `503` | 是 | 节点本地时钟低于可信基线或被判定回拨不可信 | 必须携带 |
| `payload_too_large` | `413` | 否 | 单封密文超过节点或令牌允许的最大字节数 | 否 |
| `invalid_request` | `400` | 否 | 未知外层字段、版本号非 1、`payload_len` 与解码长度不符、到期超前窗口越界或 `limit` 非法 | 否 |
| `internal_error` | `500` | 是 | 节点内部存储异常（仅用于未预期服务故障） | 可选 |

**错误响应 JSON 样本**（与 `samples::sample_error_quota_exceeded()` 同步）：

```json
{
  "error_code": "quota_exceeded",
  "message": "relay storage high watermark reached; existing unexpired envelopes preserved",
  "retry_after_secs": 60,
  "request_id": "req_01JXYZ9Z8Y7X6W5V"
}
```

---

## 6. 客户端间 E2E 密文内层业务负载契约（驿站不可见）

本节定义的数据仅由 `weiyi-core` 封装于 `ciphertext_b64` 内部（首次加友握手使用 `CiphertextContainer::ContactVerifyRequest` / `ContactVerifyAccept`，建链与群聊全部使用 OpenMLS `MlsWelcome` / `MlsCommit` / `MlsApplication`）。

### 6.1 短时单次加友口令 / 二维码格式

- 编码前缀固定为 `weiyi:v1:invite:<base64url_nopad(SignedContactInvite JSON)>`。
- 内含字段：`version`, `invite_id`, `inviter_display_name`, `inviter_identity_pubkey_b64`, `inviter_hpke_pubkey_b64`（随邀请 Ed25519 签名绑定的 RFC 9180 X25519 HPKE 公钥）, `inviter_device_id`, `identity_fingerprint`（SHA-256 派生），`issued_at_ms`, `expires_at_ms`, `temp_inbox_routes`（经邀请方签名的 `SignedRelayRouteList`），以及外层 Ed25519 `signature_b64`。

首次加友握手的 `ContactVerifyRequest` 与 `ContactVerifyAccept` 仍由 Ed25519 身份密钥签名，但昵称、KeyPackage、MLS Welcome 与永久收件路由不再明文出现在握手 JSON 中。它们被 RFC 9180 Base HPKE（X25519 / HKDF-SHA256 / ChaCha20-Poly1305）定向加密，分别以 `inviter_hpke_pubkey_b64` 和请求方设备 HPKE 公钥为收件密钥；旧明文字段缺失且不会兼容降级。HPKE 私钥材料只保存在客户端 SQLCipher 身份库中。
- 客户端扫描或粘贴非 `weiyi:v1:invite:` 内容时直接拒绝，**严禁打开任何 `http://` / `https://` 外部链接**。

### 6.2 OpenMLS 解密后的统一业务信封（`InnerEnvelope`）

`InnerEnvelope` 包含 `version: 1` 与带标签 `payload`（`type` 取值如下，严禁扩展朋友圈或已读回执）：

1. `text_message`：单聊或群聊纯文本/emoji/多行消息（含 `conversation_id`, `conversation_kind`, `message_id`, `sender_identity_id`, `sender_device_id`, `epoch`, `sent_at_ms`, `body`）。
2. `delivery_receipt`：定向端到端“已保存回执”（含 `conversation_id`, `message_id`, `epoch`, `target_device_id`, `receiver_identity_id`, `receiver_device_id`, `persisted_at_ms`；群聊仅定向发给 `target_device_id` 的 `GroupReceipt` 路由，绝不广播，绝无已读字段）。
3. `group_invite`：群主 Ed25519 签名的入群邀请，密码学绑定 `invitee_identity_id`（防止第三人转用）。
4. `group_invite_accept`：受邀者提交的同意载荷、最新 OpenMLS `key_package_b64`、签名群收件路由与签名群回执路由。
5. `group_invite_reject`：受邀者拒绝入群通知。
6. `group_invite_cancel`：群主取消待处理邀请通知。
7. `group_epoch_commit`：群主顺序提交的 `EpochCommit`（校验 `new_epoch == previous_epoch + 1`）、`mls_commit_b64`、新成员专用 `mls_welcome_b64` 及成员签名路由快照。
8. `group_leave_request`：普通成员退群申请（发给群主处理）。
9. `relay_route_update`：经既有加密会话发布的 `SignedRelayRouteList` 更新（单调递增 `route_version` + 有效期，拒绝旧版本回滚）。

**内层群文本消息 JSON 样本**（与 `samples::sample_inner_text_envelope()` 同步）：

```json
{
  "version": 1,
  "payload": {
    "type": "text_message",
    "conversation_id": "conv_group_alpha_001",
    "conversation_kind": "group",
    "message_id": "msg_01JXYZ9M1N2P3Q4R5S6T",
    "sender_identity_id": "id_alice_001",
    "sender_device_id": "dev_alice_pixel8",
    "epoch": 3,
    "sent_at_ms": 1777593600000,
    "body": "晚上七点老地方见\n记得带门禁卡 😊"
  }
}
```

**内层定向 E2E 已保存回执 JSON 样本**（与 `samples::sample_inner_delivery_receipt()` 同步）：

```json
{
  "version": 1,
  "payload": {
    "type": "delivery_receipt",
    "conversation_id": "conv_group_alpha_001",
    "message_id": "msg_01JXYZ9M1N2P3Q4R5S6T",
    "epoch": 3,
    "target_device_id": "dev_alice_pixel8",
    "receiver_identity_id": "id_bob_002",
    "receiver_device_id": "dev_bob_oneplus",
    "persisted_at_ms": 1777593601250
  }
}
```
