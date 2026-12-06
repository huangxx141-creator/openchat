# OpenChat 核心状态机设计（v1.1）

本文档以 Mermaid 状态图与迁移不变量规范单聊/群聊投递状态、冻结收件快照、驿站副本与墓碑、加友与信任、群成员与邀请、崩溃恢复边界以及签名节点路由更新。所有状态名称与 `crates/weiyi-protocol` 及 Android 客户端文案保持 100% 一致。

## 1. 单聊消息投递状态机（单调升级）

- **核心不变量**：
  - `DeviceDelivered`（“对方设备已收到”）为终态，**绝不可**被迟到的节点接纳（`RelayAccepted`）、重试或到期事件降级。
  - 超过 7 天未收到对端 E2E 持久化回执转入 `ExpiredUnconfirmed`（“未确认送达”）；若之后收到迟到但验签/解密有效的 E2E 持久化回执，允许从 `ExpiredUnconfirmed` 升级至 `DeviceDelivered`。
  - 仅在双驿站均未接纳前允许标“暂未寄存”；任一有权节点持久接纳即达 `RelayAccepted`（“已寄存”），若双站中仅一站接纳则记录降级详情并在后台补发第二站。
  - 本地落库遇磁盘满返回 `StorageFull`（“空间不足，尚未保存”），绝不伪装入队或发送成功回执。

```mermaid
stateDiagram-v2
    [*] --> StorageFull : "本地 SQLCipher 写入失败(磁盘满)"
    [*] --> Pending : "单事务写入 Message + MLS 密文 + Outbox"

    StorageFull --> Pending : "用户释放空间后手动重试落库成功"

    Pending --> Cancelled : "未开始外投前用户取消"
    Pending --> RetryableFailure : "全部目标驿站返回可恢复错误或离线"
    Pending --> RelayAccepted : "任一有权驿站持久接纳(200/201)"
    Pending --> DeviceDelivered : "直接收到有效 E2E 已保存回执"

    RetryableFailure --> RelayAccepted : "重试或换站后任一驿站接纳"
    RetryableFailure --> ExpiredUnconfirmed : "超过 7 天固定到期无回执"
    RetryableFailure --> DeviceDelivered : "收到有效 E2E 已保存回执"

    RelayAccepted --> DeviceDelivered : "收到有效 E2E 已保存回执"
    RelayAccepted --> ExpiredUnconfirmed : "超过 7 天固定到期仍无 E2E 回执"
    RelayAccepted --> RelayAccepted : "第二驿站补发成功或重复接纳(保持已寄存)"

    ExpiredUnconfirmed --> DeviceDelivered : "收到迟到的有效 E2E 已保存回执"
    ExpiredUnconfirmed --> ExpiredUnconfirmed : "迟到驿站接纳(禁止回退)"

    DeviceDelivered --> DeviceDelivered : "忽略迟到节点接纳/过期/重试事件(终态锁定)"
```

## 2. 群消息冻结收件快照状态机（`RecipientSnapshot`）

- 发送群消息瞬间，在本地 SQLCipher 同一事务内冻结分母集合 `RecipientSnapshot`（**自动排除发送者自身设备**）。
- 后续群内加人、成员退群或被移除，**绝不增删改写历史消息的 `RecipientSnapshot`**。
- 群成员没有签名群路由时，仍计入分母；其原始密文以 `route_pending` 留在本机 Outbox。恢复有效群路由后沿用同一密文、投递 ID 和固定到期时间，不借用联系人写权限，也不重新推进 MLS。
- 重开本地库或离线重连后，群发先保持为草稿。至少一座启用的常规收件站成功读到当轮最后一页，才能解除同步限制；仅临时邀请信箱可用、或所有服务器均不可达，都不算成功。
- 群气泡摘要始终渲染为 `X/Y 台成员设备已收到`（`X` 为快照内处于 `DeviceDelivered` 的设备数，`Y` 为冻结分母总数），绝不渲染“全员已送达”或“已读”。
- 每台收件设备的 `ReplicaDeliveryState` 同样遵循单调迁移规则：

```mermaid
stateDiagram-v2
    [*] --> Pending : "发送事务冻结分母(排除发送者)"
    Pending --> RetryableFailure : "该设备全部收件驿站均未接纳"
    Pending --> RelayAccepted : "该设备任一收件驿站持久接纳"
    Pending --> DeviceDelivered : "收到该设备定向 E2E 已保存回执"

    RetryableFailure --> RelayAccepted : "后台重试接纳"
    RetryableFailure --> ExpiredUnconfirmed : "超出 7 天固定到期"
    RetryableFailure --> DeviceDelivered : "收到该设备定向 E2E 回执"

    RelayAccepted --> DeviceDelivered : "收到该设备定向 E2E 已保存回执"
    RelayAccepted --> ExpiredUnconfirmed : "超出 7 天固定到期无回执"

    ExpiredUnconfirmed --> DeviceDelivered : "迟到有效定向 E2E 回执"
    DeviceDelivered --> DeviceDelivered : "终态锁定(不可降级)"
```

## 3. 驿站单副本生命周期与防复活墓碑状态机

- 每个 `(mailbox_handle, delivery_id)` 在单个驿站实例上的完整生命周期如下：
  - 首次接纳计算 `effective_expires_at = min(envelope.expires_at_ms, accepted_at_ms + 7d)`；
  - 同 `(mailbox_handle, delivery_id)` 同密文 SHA-256 幂等返回原结果；不同密文 SHA-256 返回 `409 conflict_payload`；
  - 收件方使用合法 `Ack` 能力令牌 + 本节点本副本 `ack_token` 调用 `POST /v1/receipts` 后，密文立即物理删除，并保留不含正文的墓碑至原 `effective_expires_at`，拦截任何重放导致的“死信复活”。

```mermaid
stateDiagram-v2
    [*] --> Rejected : "鉴权失败 / 413 超大 / 410 已过期 / 503 时钟不可信 / 507 满配额 / 429 限流"
    [*] --> Queued : "POST /v1/envelopes 首次校验通过并 WAL 持久化"

    Queued --> Queued : "同 delivery_id 同 SHA-256(幂等返回原结果)"
    Queued --> Queued : "GET /v1/inbox 分页拉取(至少一次，不删副本)"
    Queued --> ConflictRejected : "同 delivery_id 异 SHA-256(409 conflict_payload，保持原副本不变)"
    ConflictRejected --> Queued : "原副本不受影响"

    Queued --> Tombstoned : "POST /v1/receipts 校验通过(删密文 + 写无正文墓碑至原到期)"
    Queued --> ExpiredReclaimed : "now_ms >= effective_expires_at(读路径立即屏蔽 + 后台回收)"

    Tombstoned --> Tombstoned : "重放 POST /v1/envelopes(返回 already_acknowledged，绝不复活)"
    Tombstoned --> Tombstoned : "重放 POST /v1/receipts(幂等返回 already_cleaned)"
    Tombstoned --> Purged : "now_ms >= original_expires_at(墓碑到期清理)"

    ExpiredReclaimed --> [*]
    Purged --> [*]
```

## 4. 加友邀请与联系人信任状态机

- 严禁未加友直接向永久信箱写入；只能使用邀请携带的临时信箱限额写令牌提交一次确认请求。
- 已验证联系人若后续被检测到身份公钥/指纹变化，必须自动转入 `IdentityChanged` 并暂停自动发送。
- 拉黑（`Blocked`）仅阻断单聊新发与新收，**不删除对方已存记录，不退出共同群**。

```mermaid
stateDiagram-v2
    [*] --> InviteScanned : "扫描/粘贴 weiyi:v1:invite: 口令并验签"
    InviteScanned --> InviteRejected : "外部 URL / 签名无效 / 指纹不符 / 已过期"
    InviteScanned --> PendingConfirm : "离线或在线展示名片与安全指纹，用户确认添加"

    PendingConfirm --> WaitingNetwork : "当前离线(不得提前标已验证)"
    WaitingNetwork --> RequestSent : "联网后向临时邀请信箱投递 ContactVerifyRequest"
    PendingConfirm --> RequestSent : "在线向临时邀请信箱投递 ContactVerifyRequest"

    RequestSent --> Verified : "收到并验签 ContactVerifyAccept + 成功处理双设备 MLS Welcome"
    Verified --> IdentityChanged : "检测到对方身份公钥或安全指纹变更(暂停自动发送)"
    IdentityChanged --> Verified : "用户线下核对安全指纹并手动重新确认"

    Verified --> Blocked : "用户拉黑(阻断私聊，不退共同群，不删对方已存记录)"
    Blocked --> Verified : "用户解除拉黑"
    Verified --> Deleted : "删除联系人(仅删本机关系与记录)"
```

## 5. 群邀请、20 人名额与群成员生命周期状态机

- 群创建与每次新增邀请前，强校验 `active_members + pending_invites + new_invites <= 20`。
- 群邀请密码学绑定 `invitee_identity_id`，任何第三人 D 转用发给 C 的邀请均在验签阶段拒绝。
- 群主单点按序提交 `EpochCommit`；普通成员退群本机立即进入 `LeavePending` 停发停提醒，待群主提交新 Epoch 后正式进入 `Left`。群内剩 2 人仍维持群会话，绝不降级为单聊。
- **同意邀请不等于本机已入群。** 受邀者发出接受 → 群主收取、提交并发出 Welcome → 受邀者拉取并落库。群主提交时受邀者可以不在线；查询群详情的成功边界是最后一步，不是点击“同意”。

```mermaid
stateDiagram-v2
    state "群邀请生命周期 (InviteState)" as InvFlow {
        [*] --> InvPending : "群主检查(已加入+待处理<20)并签发定向邀请"
        InvPending --> InvAccepted : "目标受邀者同意并回传 KeyPackage + 路由"
        InvPending --> InvRejected : "受邀者拒绝(释放预留名额)"
        InvPending --> InvCancelled : "群主取消待处理邀请(释放预留名额)"
        InvPending --> InvExpired : "超出邀请有效期(释放预留名额)"
        InvAccepted --> MemberCommitted : "群主顺序提交新 EpochCommit + 发送 MLS Welcome"
    }

    state "群成员生命周期 (MemberState)" as MemFlow {
        [*] --> Active : "创群(群主) 或 处理 Welcome 入群"
        Active --> LeavePending : "普通成员点击退群(本机立即禁发停提醒)"
        LeavePending --> Left : "群主提交移除 EpochCommit(保留历史，不可发不可解新文)"
        Active --> Removed : "群主移除并提交新 EpochCommit(保留历史，不可发不可解新文)"
    }
```

## 6. 收发崩溃安全与三类故障注入点状态机（对应 T02）

为使 `weiyi-e2e` 能够确定性验证真实崩溃恢复，`weiyi-core` 在关键事务边界提供可控故障点：

```mermaid
stateDiagram-v2
    state "发送侧原子边界" as SendTx {
        [*] --> PrepareSend : "校验成员未变(若变则弹确认)"
        PrepareSend --> TxCommitted : "单 SQLCipher 事务: Message + MLS加密1次 + 新MLS状态 + 冻结Snapshot + Outbox密文"
        TxCommitted --> CrashPointC : "Failpoint::AfterEncryptBeforeSend(重启直接重投 Outbox 既有密文，不重推 MLS)"
        TxCommitted --> RelayFanout : "向目标 N1/N2 驿站投递 Outbox 副本"
        CrashPointC --> RelayFanout : "进程重启恢复扫描 Outbox"
    }

    state "接收侧原子边界" as RecvTx {
        [*] --> PulledFromRelay : "GET /v1/inbox 拉取不透明副本"
        PulledFromRelay --> DedupCheck : "查 InboxDedup"
        DedupCheck --> ReplayFastPath : "已命中(跳过 MLS 解密与插库，不增未读)"
        DedupCheck --> DecryptedReady : "未命中: OpenMLS 解密 + 校验发送者与群权限"
        DecryptedReady --> CrashPointA : "Failpoint::BeforeCommit(事务未提交，重启重拉同一副本且节点未清)"
        DecryptedReady --> LocalCommitted : "单 SQLCipher 事务: 新MLS状态 + InboxDedup + Message + 待发E2E回执"
        LocalCommitted --> CrashPointB : "Failpoint::AfterCommitBeforeAck(已落库但未清节点，重启命中去重并补发ACK与回执)"
        LocalCommitted --> AckAndReceipt : "POST /v1/receipts 清理本节点本副本 + 发送定向 E2E 回执"
        ReplayFastPath --> AckAndReceipt : "幂等补发 ACK 与应有 E2E 回执"
    }
```

## 7. 签名节点路由更新防回滚状态机

```mermaid
stateDiagram-v2
    [*] --> RouteReceived : "经现有加密会话收到 RelayRouteUpdate"
    RouteReceived --> Rejected : "Ed25519 验签失败 / 公钥不符 / 非 HTTPS(生产) / 已过期"
    RouteReceived --> RollbackRejected : "route_version <= last_accepted_version"
    RouteReceived --> ActiveRouteUpdated : "验签通过且 route_version 严格递增(落盘更新最后有效路由)"
```
