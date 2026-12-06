# ADR-001：端到端加密协议、本地存储事务边界与去中心化中继架构决策

- **状态**：已冻结并通过 M0 双技术探针实证（Windows x64 `x86_64-pc-windows-msvc` 实测通过：`OpenMLS 0.9.2` + `rusqlite 0.37.0` / `bundled-sqlcipher-vendored-openssl`）
- **适用范围**：OpenChat Android 邀请制技术预览首版（修订版 v1.1）
- **决策人**：架构与协议契约层（`architect`）

## 1. 背景与核心约束

OpenChat 首版必须在同一版本交付**单聊**与**最多 20 人群聊**，同时满足以下刚性工程要求：

1. **端到端加密真实可靠**：不得自写加密原语，不得用“N 个私聊气泡拼接”冒充群聊，必须满足新成员不可读历史旧文、移除或退群后不可读新版本群消息。
2. **离线与弱网可补收**：支持最长 7 天离线寄存与双驿站副本容灾，并严格保证崩溃重启不丢消息、不重复未读、不导致加密棘轮分叉。
3. **真正去中心化**：本地生成身份，不依赖中心账号目录；允许移除全部内置推荐节点，仅凭自托管 HTTPS 驿站即可完成单聊与群聊。
4. **首版复杂度可控**：单台 Android 活动设备、无换机恢复、无朋友圈、无富媒体、无已读回执、无群主转让。

## 2. 核心架构决策

### 决策一：单聊与群聊统一采用 MLS（RFC 9420 / RFC 9750，候选实现 OpenMLS）

- **单聊实现**：由双方各自验证过的单台设备组成 **2 成员 OpenMLS 组**。
- **群聊实现**：由群主与已验证联系人组成**真实多成员 OpenMLS 组**（上限 20 个账号，含群主及待处理邀请预留名额）。
- **单次组加密 + 冻结快照扇出**：发送群消息时，发件端仅对明文内层信封执行**一次** OpenMLS 组加密生成密文，然后按发送瞬间冻结的 `RecipientSnapshot`（排除发送者自身）为每位成员设备的目标收件驿站生成独立 `delivery_id` 的外层信封副本并扇出。
- **选择理由**：
  - 单聊与群聊复用同一套经 IETF 标准化（RFC 9420）与形式化分析的 TreeKEM 协议栈，大幅压缩状态机与密码学审计面；
  - 天然提供组内前向保密（FS）与成员变更提交后的后向安全（PCS），从协议层保证新成员无法解密入群前旧文、被移/退群成员无法解密新 Epoch 密文；
  - 避免“客户端扇出 N 份两两 Double Ratchet 密文”的膨胀、一致性分叉与实现复杂度。

### 决策二：OpenMLS `StorageProvider` 与业务表共享同一 SQLCipher 加密数据库与同一事务边界

- **实现方式**：在 `weiyi-core` 中实现基于 SQLCipher（`rusqlite` + `bundled-sqlcipher-vendored-openssl`）的 OpenMLS `StorageProvider`，将 OpenMLS 组状态、密钥材料与 `Identity`, `Device`, `Contact`, `Conversation`, `Message`, `Outbox`, `InboxDedup`, `ReplicaReceipt`, `Group`, `Member`, `Invite`, `EpochCommit`, `RecipientSnapshot`, `Draft`, `SignedRelayRoute` 存放在**同一 SQLCipher 加密数据库文件**中。
- **崩溃安全原子边界**：
  - **发送事务**：在同一个 SQLCipher 事务内完成 `Message` 落盘、OpenMLS 加密一次、OpenMLS 新状态持久化、冻结 `RecipientSnapshot`、以及将已加密密文和固定 7 天 `expires_at_ms` 写入 `Outbox`。进程若在加密后、网络发送前崩溃，重启后直接重投 `Outbox` 中既有密文，绝不重新加密或重复推进 MLS 状态。
  - **接收事务**：校验会话与发送者 → OpenMLS 解密 → 查询/写入 `InboxDedup` → 持久化新 MLS 状态 + 业务 `Message` + 待发定向 E2E 回执任务，**全部在同一 SQLCipher 事务内提交**。事务提交前绝不向驿站发送清理回执；事务提交后若在 ACK 前崩溃，重启重新拉取同一副本将命中 `InboxDedup`，不重复推进 MLS 状态、不插重复消息、不增未读，仅幂等补发驿站清理 ACK 与 E2E 回执。

### 决策三：四级本地密钥层次与 Android Keystore 硬件包裹

1. **账号身份私钥（Ed25519）**：本地生成，仅存 SQLCipher 加密域内，永不通过 FFI 暴露给 Flutter UI。
2. **设备凭据密钥（OpenMLS Credential / SignatureKey）**：绑定当前单台 Android 设备。
3. **会话级 MLS 状态**：按 `conversation_id` 隔离，随每次加解密与 `EpochCommit` 在 SQLCipher 同事务推进。
4. **独立随机 32 字节 SQLCipher 数据密钥（DEK）**：由系统安全随机源生成，经 `AndroidKeyStore`（优先 StrongBox，不可用时回落硬件 TEE 并向核心上报真实安全级别）AES-256-GCM 密钥包裹存储；解包需通过 `BiometricPrompt` 并支持 `DEVICE_CREDENTIAL`（系统锁屏 PIN/图案/密码）回退。
5. **硬安全策略**：
   - 若设备未配置安全锁屏（`KeyguardManager.isDeviceSecure == false`），拒绝静默降级为弱保护或明文密钥；
   - P0 **不使用** Passkey 派生主密钥；
   - P0 **不把**生物特征当作跨设备备份口令；
   - 禁用 `android:allowBackup` 与云数据提取规则，默认启用 `FLAG_SECURE`。

### 决策四：极简哑驿站（Dumb Relay）、三权分离能力令牌与签名路由防回滚

- **驿站职责极简**：独立 Rust 进程 `weiyi-relay` 仅暴露 `/v1/envelopes`、`/v1/inbox`、`/v1/receipts`、`/v1/health` 四个端点，使用 SQLite WAL 持久化队列；外层信封强制 `#[serde(deny_unknown_fields)]`，仅允许 6 个非业务字段，严禁解析密文。
- **能力令牌三权分离**：`Read`、`Write`（细分 `Contact`、`Group`、`GroupReceipt`、`TempInvite`）、`Ack` 严格隔离，支持 `CapabilityKeyRing` 版本轮换与 `RevocationEntry` 撤销；副本清理要求收件方设备绑定 `Ack` 令牌与节点副本专属 `ack_token` 双重匹配。
- **7 天固定到期与防复活墓碑**：首次发件确定固定到期时间，节点取 `min(envelope.expires_at_ms, accepted_at_ms + 7d)`，读路径即时过滤过期信封；签收删除密文后写入不含正文的墓碑直至原固定到期，彻底杜绝已清理副本被重放复活。
- **去中心化与路由更新**：推荐节点可完全删除；收件节点变更由收件方用 Ed25519 私钥签名 `SignedRelayRouteList`（含单调递增 `route_version` 与 `expires_at_ms`）并经既有加密会话发布，接收方严格拒绝旧版本回滚。

### 决策五：群主单点顺序提交 `EpochCommit` 与乱序容错

- 首版群成员变更（加人、移人、同意退群）统一由**群主按前序已确认 Epoch 顺序串行提交**。群主重启时优先恢复本地未完成提交，杜绝并发多写导致的 MLS 树分叉。
- 群主离线期间，若群成员表稳定，现有成员可继续正常加密互发群消息；涉及成员变更的邀请接受或退群申请保持待处理状态直至群主恢复上线。
- 普通成员若因网络乱序先收到未来 Epoch 的应用消息，端侧执行有界缓存等待前置 `EpochCommit` 补齐；若跨 7 天寄存期仍无法补齐，则诚实提示需群主重新邀请，**绝不降级明文或跳过校验**。

## 3. 已评估并否决的替代方案

| 备选方案 | 否决原因 |
| --- | --- |
| N 对两两私聊（Pairwise Double Ratchet）拼群 | 明确违反规格红线；20 人群需 19 倍加密与密钥维护成本，成员变更时易产生分歧视图且缺乏统一群 Epoch 语义 |
| 自写 X25519 + HKDF + AES-GCM 群协议 | 明确违反“严禁自写加密原语”红线，容易在重放、乱序、成员移除后向安全上引入致命漏洞 |
| OpenMLS 状态单独落文件系统，业务数据落 SQLCipher | 破坏单库原子事务边界；进程在两处落盘之间崩溃会导致棘轮前进但消息未落库（永久丢信）或消息落库但棘轮未推进（解密失败） |
| 驿站支持明文搜索或基于服务端用户 ID 路由 | 破坏端到端机密性与去中心化判据，扩大驿站泄露面 |
| 多成员并发无锁提交 MLS Commit（无中心排序服务 Delivery Service） | 在去中心化多独立驿站架构下没有全局线性排序器，并发 Commit 极易分叉死锁，超出首版 20 人熟人群复杂度预算 |

## 4. 已知权衡与 M0 探针实证记录

- **元数据边界**：MLS 与哑驿站机制不提供群关系匿名（详见 [docs/threat-model.md](threat-model.md) 第四节）。
- **无中心目录的取舍**：首版通过扫码/口令核对指纹建链，不支持手机号查人或公开搜索。
- **M0 双探针实证结论（`cargo test -p weiyi-core --test m0_probes` 实跑通过，exit 0）**：
  - **探针 A（SQLCipher 加密与重启持久）**：`rusqlite 0.37.0`（`bundled-sqlcipher-vendored-openssl` + `OpenSSL 3.6.3`）使用 32 字节随机 DEK 加密落盘，验证 `PRAGMA cipher_version` 非空、磁盘原始字节零明文且非 `SQLite format 3` 头、错误密钥触发 `sqlcipher_page_cipher: hmac check failed for pgno=1` 拒绝打开、正确密钥重启完整可读。
  - **探针 B（OpenMLS 三成员建群、前向保密、移除拒读与重启）**：`openmls 0.9.2`（`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`）经 `SqlCipherMlsStorage` 与业务表共享同一 SQLCipher 连接与原子事务，实测通过 A/B/C 三成员建群互通、事务回滚恢复、B/C 重启与乱序收件、新成员 D 拒读入群前旧文、移除 B 推进 Epoch 后 B 拒读新文且不可发新消息但保留本地历史。
  - 完整实测锁定依赖与开源许可清单见 [docs/licenses-and-deps.md](licenses-and-deps.md)。
