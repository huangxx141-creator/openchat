# OpenChat 首版产品范围与边界说明（v1.1）

本文档定义 OpenChat Android 与 iPhone 邀请制技术预览首版（修订版 v1.1）的开发目的、精确交付范围、硬边界、严禁功能清单与去中心化判据。任何实现、接口、数据库表与测试用例均不得超出本文件界定的边界。

## 0. 开发目的四语摘要（Purpose in Four Languages）

- **简体中文**：为熟人与 ≤20 人小群体提供无需手机号、不绑官方中心服务器、基于标准 OpenMLS + SQLCipher 同库事务 + 自托管双 HTTPS 哑驿站的纯文字单聊与小群聊工具，并以共享 Rust 核心配合原生 Android Java / iPhone UIKit 薄壳验证超轻量可审计客户端架构（技术预览版，非已审计高危生产软件）。
- **English**: Provide an invite-only, phone-number-free, server-independent end-to-end encrypted text messenger for 1-on-1 and ≤20-member group chats using RFC 9420 OpenMLS, crash-atomic SQLCipher storage, and self-hostable 7-day HTTPS dumb relays, paired with ~5 MiB native Android/iOS thin shells over a shared Rust core (unaudited technical preview; see [README.en.md](../README.en.md)).
- **Русский**: Создать децентрализованный текстовый мессенджер по приглашениям без телефона и привязки к центральным серверам только для личных диалогов и малых групп до 20 участников на базе OpenMLS, атомарного хранилища SQLCipher и самохостируемых HTTPS-реле с 7-дневным TTL, с общим Rust-ядром и нативными оболочками Android/iOS без Flutter и WebView (техническое превью; см. [README.ru.md](../README.ru.md)).
- **日本語**: 電話番号や公式中央サーバーに依存せず、標準 OpenMLS・SQLCipher アトミックトランザクション・7日間期限の自己ホスト型 HTTPS リレーを用いて「1対1チャット」と「最大20名のグループチャット」のみを堅牢に実現する招待制テキスト通信ツールおよび共通 Rust コア＋Android/iOS ネイティブ薄層シェルの技術プレビュー実装（[README.ja.md](../README.ja.md) 参照）。

## 1. 首版核心交付（缺一不可，同版交付）

1. **和一个人私聊（单聊）**
   - 本地离线生成 Ed25519 账号身份密钥与单设备凭据，不要求手机号、邮箱或云端注册。
   - 通过短时单次使用的 OpenChat 邀请二维码或口令（兼容前缀 `weiyi:v1:invite:`）交换身份指纹与签名临时收件节点，核对名片与安全指纹后建立由 2 台已验证设备组成的 OpenMLS 组。
   - 支持纯文本、emoji 与多行输入；支持断网队列、重启续传、7 天内离线补收、双驿站副本容灾、本地加密库全文搜索、本机记录删除（非撤回）、联系人删除与拉黑（拉黑不删对方已存记录，不退出共同群）。
2. **和一群人聊天（群聊）**
   - 仅允许从已验证联系人中选择成员创建群聊；群主为首名成员。
   - 使用真实多成员 OpenMLS 组（RFC 9420 / RFC 9750）；发送群消息时仅执行一次 MLS 组加密，随后依据发送瞬间冻结的 `RecipientSnapshot`（排除发送者自身）向各成员设备的收件节点扇出不透明密文副本。
   - 群主拥有邀请、取消待处理邀请、移除成员与顺序提交 `EpochCommit` 的权限；普通成员拥有接受/拒绝发给自己的邀请、群内发言、查看成员列表与发起退群的权限。
   - 群聊送达状态仅展示定向收集的设备持久化计数（如 `1/2 台成员设备已收到`）及逐设备详情，严禁展示“全员已送达”或“已读人数”。

## 2. 硬性规模与工程上限

| 维度 | 首版硬上限 / 规则 | 依据与对应校验位置 |
| --- | --- | --- |
| 消息形态 | 仅纯文本、emoji、多行输入；单条文本 ≤ 16 KiB UTF-8 | `weiyi-protocol::constants::MAX_TEXT_MESSAGE_BYTES` |
| 单封外层密文体积 | 默认 ≤ 256 KiB（临时邀请信箱默认 ≤ 64 KiB） | `DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES` / `DEFAULT_TEMP_INVITE_MAX_PAYLOAD_BYTES` |
| 群人数上限 | 每群最多 **20 个账号**（含群主），且 `已加入活跃人数 + 待处理邀请预留名额 ≤ 20` | `MAX_GROUP_MEMBERS = 20`；`check_group_capacity` |
| 群可见性 | 非公开、不可搜索、不可通过公开链接加入；仅群主向已验证联系人发起定向签名邀请 | `SignedGroupInvite::verify_for_invitee` |
| 设备模型 | 每账号单台活动设备（Android 或 iPhone）；明确告知卸载或丢失设备无云端找回承诺 | 首屏与“我”页提示；Android `allowBackup=false` / iOS `isExcludedFromBackup=true` |
| 离线寄存期限 | 首次发件确定固定到期时间，最长 **7 天（604,800,000 ms）**；重传/重启/搬运不续期 | `MAX_ENVELOPE_TTL_MS`；`compute_effective_expires_at_ms` |
| 群退化规则 | 群内仅剩 2 人仍保持群会话，绝不合并为单聊；群成员不自动成为联系人，无群外私信权限 | `ConversationKind::Group` 独立生命周期 |
| 群主退出限制 | 群内尚有其他活跃成员时禁止群主直接退出，首版不支持群主转让 | UI 置灰说明 + `weiyi-core` 强校验 |
| 离线成员变动保护 | 发送时若检测到群成员版本变化，拦截自动发送并弹窗提示“群成员已变化，请确认发送” | `weiyi-core` 草稿保护 + Android 确认弹窗 |

## 3. 明确排除与严禁清单（Out of Scope）

以下能力在首版中**全部不做**，且禁止在代码、数据库 Schema、HTTP API、UI 菜单、测试用例或后续路线占位中出现：

- **严禁朋友圈**（无入口、无数据表、无 API、无测试、无“敬请期待”占位）。
- 严禁图片、短视频、文件附件、语音消息、位置分享、红包或转账。
- 严禁实时语音通话与视频通话。
- 严禁多端同时在线、多设备历史同步、云端密钥托管或换机自动找回。
- 严禁已读回执（“已读勾”“几人已读”）、正在输入状态提示、在线状态展示。
- 严禁公开群广场、群号搜索、群二维码免审核进群、群主转让、多级管理员。
- 严禁荣誉体系、等级排行、小程序、内置浏览器、打开邀请中的外部 HTTP/HTTPS URL。
- 严禁在驿站节点执行消息全文搜索或关键字索引（搜索仅在客户端 SQLCipher 本地执行）。

## 4. 去中心化核心判据（必须经 T06 与 T13 实证）

OpenChat 的“去中心化”以可证伪的工程行为而非营销口号定义：

1. **无中心身份注册**：账号身份密钥在客户端本地生成，无需任何官方服务器签发账号或维护好友关系表。
2. **推荐节点可完全移除**：客户端允许删除全部内置推荐节点与推送网关，仅配置用户自托管 HTTPS 驿站地址。
3. **邀请自携带路由**：单次加友二维码/口令携带邀请人身份指纹与经其签名的临时收件节点描述；双方建立加密会话后，通过经收件方签名、单调递增版本并附带有效期的 `SignedRelayRouteList` 动态更新收件节点（严格拒绝旧版本回滚）。
4. **零官方节点完整可用**：关闭所有官方节点后，仅凭自托管双节点（N1/N2）即可从零完成新用户建号、扫码/口令加友、单聊互发、建群、群聊互发与离线补收（单站停机时另一站仍可补收，两站全停则明确报错不假装成功）。

## 5. 共享数据模型边界

客户端 SQLCipher 加密库中仅维护以下受控领域实体：

- **基础实体**：`Identity`、`Device`、`Contact`、`Conversation`、`Message`、`Outbox`、`InboxDedup`、`ReplicaReceipt`、`Draft`、`SignedRelayRoute`。
- **群聊实体**：`Group`、`Member`、`Invite`、`EpochCommit`、`RecipientSnapshot`。
- **OpenMLS 持久化表**：通过自定义 `StorageProvider` 与上述业务表处于**同一 SQLCipher 数据库与同一事务边界**。
