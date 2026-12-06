# OpenChat 仓库协作与工程硬规则（AGENTS.md）

本文件规定所有开发者与自动化代理在本仓库中的唯一事实边界、目录归属、安全红线与验收纪律。

## 1. 产品唯一范围与严禁红线

- **首版只做两件事**：
  1. 和一个人私聊（单聊，基于双设备 OpenMLS 组）。
  2. 和一群人聊天（群聊，基于真实多成员 OpenMLS 组，每群最多 20 个账号，含群主与待处理邀请预留名额）。
- **同版交付**：单聊与群聊必须在同一技术预览版本中联合验收，不得拆成“只做单聊的 MVP”。
- **严禁范围越界**：
  - 严禁建设朋友圈（不建入口、不建表、不建 API、不建测试、不留后续里程碑占位）。
  - 严禁实现图片、文件、语音、音视频通话、多端同时在线、换机云端找回、荣誉排行、小程序、已读回执、群主转让、公开群搜索或外部 URL 跳转。
- **严禁自写加密原语**：
  - 端到端会话与群组加密必须使用成熟 RFC 9420/9750 协议库（OpenMLS）及其标准密码学套件；本地加密库必须使用 SQLCipher；签名/摘要/MAC 必须使用成熟 RustCrypto 库（`ed25519-dalek`、`sha2`、`hmac`）。
  - 严禁使用“N 个私聊气泡拼接伪造群聊”。

## 2. 仓库目录边界与单一职责

| 路径 | 职责 | 约束 |
| --- | --- | --- |
| `crates/weiyi-protocol/` | 共享协议契约层（Wire DTO、能力令牌、错误码、邀请/签名路由、内层 E2E 负载、JSON 样本） | 纯 Rust、零原生 C 依赖；`weiyi-relay` 与 `weiyi-core` 的唯一契约来源 |
| `crates/weiyi-relay/` | 独立 Rust 驿站进程与可嵌入测试库（SQLite WAL 队列、防复活墓碑、7 天到期、高水位配额、HTTPS） | 严禁读取或解析外层密文内容；严禁日志输出密文/明文/用户标识/IP |
| `crates/weiyi-core/` | 客户端领域核心（OpenMLS + SQLCipher 同库事务、状态机、双驿站收发、路由防回滚、故障注入） | 唯一掌握身份私钥、设备凭据与 MLS 状态；UI 层严禁接触明文私钥 |
| `crates/weiyi-ffi/` | Rust C-ABI FFI、移动端 JSON 视图（`src/mobile/`）与头文件 `include/weiyi_ffi.h` | 仅暴露命令/分页查询/脱敏事件流，不暴露原始密钥字节 |
| `crates/weiyi-e2e/` | 独立多进程/双驿站端到端验收矩阵（T01–T13）与性能压测套件 | 必须使用真实独立 SQLCipher 文件、独立 OpenMLS 状态与真实双驿站实例 |
| `apps/openchat_android/` | 当前主 Android Java 平台壳与原生 Keystore/扫码桥接 | 固定三底栏（消息/联系人/我）、`allowBackup=false`、`FLAG_SECURE`、无安全锁屏不静默降级；不依赖 Flutter/Gradle 构建 Rust APK |
| `apps/openchat_ios/` | iPhone UIKit 平台壳、相机、Keychain、Xcode 工程及系统边界测试 | 共用 Rust mobile 页面及核心；无密码不开库，有库缺钥不重建；普通系统截图不能禁止。宿主验证、设备 SDK 链接、模拟器启动、真机互聊分别记录 |
| `apps/weiyi_android/` | 保留的 Flutter 对照客户端与历史视觉/行为基线 | 仅用于对照和回归，不是当前 Rust 主客户端或新 APK 构建依赖 |
| `deploy/` | 双节点 N1/N2 HTTPS 部署、Dockerfile、docker-compose、systemd、回滚 SOP 与压测脚本 | 非 root 运行、数据卷独立且默认不自动备份密文卷 |
| `docs/` | M0 架构、威胁模型、ADR、状态机、API 契约、许可清单、验收检查项与 M3 验收报告 | 所有接口与状态文案与代码严格一致 |

## 3. 关键工程不变量

1. **外层信封最小化**：`POST /v1/envelopes` 严格只接受 `version`, `delivery_id`, `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64` 六个字段（`#[serde(deny_unknown_fields)]`）。
2. **能力令牌三权分离**：`Read`、`Write`（细分 `Contact`、`Group`、`GroupReceipt`、`TempInvite`）、`Ack` 不可混用；清理副本必须同时满足设备绑定 `Ack` 能力令牌与本节点本副本 `ack_token`。
3. **7 天硬边界**：首次发件确定固定 `expires_at_ms`；节点接纳时取 `min(envelope.expires_at_ms, accepted_at_ms + 7d)`；重传、重启、搬运不续期；读路径第一时间过滤已到期信封；签收后写入不含正文的墓碑至原固定到期防复活。
4. **崩溃安全同库原子事务**：
   - 发送侧：落库 `Message` + MLS 加密一次 + 更新 MLS 状态 + 冻结 `RecipientSnapshot`（排除发送者）+ 写入 `Outbox` 必须在同一 SQLCipher 事务内提交；重启重投旧密文绝不重复推进 MLS 状态。
   - 接收侧：校验 → MLS 解密 → `InboxDedup` 去重 → 写入新 MLS 状态 + 写入 `Message` + 入队待发 E2E 回执，必须在同一 SQLCipher 事务内提交；提交前绝不清理节点副本，提交后重复副本命中去重表不重复推进 MLS 状态但补发 ACK/回执。
5. **去中心化与独立网络**：零官方默认节点下，仅凭邀请中携带的自托管 HTTPS 节点地址即可完成加友、单聊、建群与群聊；路由更新必须经收件方 Ed25519 签名、单调递增版本号并拒绝回滚。
6. **诚实构建与四档证据**：
   - 可在本地直接运行 `cargo test --workspace`，并单独运行 `cargo test -p weiyi-ffi --lib` 验证 Rust mobile 视图（在同步云盘目录开发时建议配置独立 `CARGO_TARGET_DIR`，避免同步海量中间产物）；若需卸载 Rust 或旧 Flutter 对照构建至局域网构建机，可通过被 `.gitignore` 忽略的 `.env.local` 配置 `WEIYI_REMOTE_HOST` 与 `WEIYI_REMOTE_BUILD_ROOT` 后运行对应脚本。
   - 当前主客户端的 Java 平台层必须用 Android SDK `android.jar` 实际 `javac` 编译检查；新 APK 未实际构建、安装和验收前，不得在文档或 CI 之外声称通过。
   - 严禁在 git 跟踪文件中写入个人路径、私有主机名、内网 IP 或凭据；严禁伪造未执行的编译或测试结果；验收报告必须严格区分「代码与自动化」「模拟多进程环境」「Android 真机联调」「真实用户测试」四档证据。
