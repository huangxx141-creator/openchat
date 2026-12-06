//! OpenChat 协议全局常量与硬边界定义。
//!
//! 所有上限均与 `docs/scope.md`、`docs/api-contract.md` 保持单一事实来源（SSOT）。

/// 协议外层与内层主版本号（v1）。
pub const PROTOCOL_VERSION: u8 = 1;

/// 单封信封最长寄存时间：7 天（毫秒）。
/// 节点在接纳时必须执行 `min(envelope.expires_at_ms, accepted_at_ms + MAX_ENVELOPE_TTL_MS)`。
pub const MAX_ENVELOPE_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// 允许客户端声明到期时间超出 `accepted_at_ms + 7d` 的最大时钟偏差容忍窗口（15 分钟）。
/// 在容忍窗口内会被截断为 `accepted_at_ms + 7d`；超出该窗口视为非法请求直接拒收。
pub const DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS: u64 = 15 * 60 * 1000;

/// 令牌签发时间允许的超前时钟偏差容忍窗口（5 分钟）。
pub const DEFAULT_CLOCK_SKEW_TOLERANCE_MS: u64 = 5 * 60 * 1000;

/// 驿站本地时钟最低可信基准时间（2024-01-01T00:00:00Z，毫秒）。
/// 低于此值说明主机未同步时间或时钟回拨异常，必须进入 `clock_untrusted` 拒收状态。
pub const MIN_SANE_UNIX_EPOCH_MS: u64 = 1_704_067_200_000;

/// 单封不透明密文默认最大字节数（256 KiB，覆盖 MLS Commit/Welcome 与长文本）。
pub const DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES: usize = 256 * 1024;

/// 临时邀请信箱单封默认最大字节数（64 KiB，防止匿名填充攻击）。
pub const DEFAULT_TEMP_INVITE_MAX_PAYLOAD_BYTES: usize = 64 * 1024;

/// 单条业务文本消息最大 UTF-8 字节数（16 KiB）。
pub const MAX_TEXT_MESSAGE_BYTES: usize = 16 * 1024;

/// 每群硬上限：最多 20 个账号（含群主及待处理邀请预留名额）。
pub const MAX_GROUP_MEMBERS: usize = 20;

/// 用户昵称最大字符数。
pub const MAX_DISPLAY_NAME_CHARS: usize = 64;

/// 群名称最大字符数。
pub const MAX_GROUP_NAME_CHARS: usize = 64;

/// 收件箱分页默认拉取条数。
pub const DEFAULT_INBOX_LIMIT: u32 = 50;

/// 收件箱分页单次最大拉取条数。
pub const MAX_INBOX_LIMIT: u32 = 200;

/// 匿名/不透明标识符最小长度。
pub const MIN_OPAQUE_ID_LEN: usize = 8;

/// 匿名/不透明标识符最大长度。
pub const MAX_OPAQUE_ID_LEN: usize = 128;

/// 加友二维码/口令唯一合法前缀（严禁打开 http/https 等外部 URL）。
pub const INVITE_CODE_PREFIX: &str = "weiyi:v1:invite:";

/// 能力令牌编码前缀。
pub const CAPABILITY_TOKEN_PREFIX: &str = "wycap1";

/// 副本清理令牌编码前缀。
pub const REPLICA_ACK_TOKEN_PREFIX: &str = "wyack1";

/// HTTP 标准路由路径常量。
pub const PATH_POST_ENVELOPES: &str = "/v1/envelopes";
pub const PATH_GET_INBOX: &str = "/v1/inbox";
pub const PATH_POST_RECEIPTS: &str = "/v1/receipts";
pub const PATH_GET_HEALTH: &str = "/v1/health";
