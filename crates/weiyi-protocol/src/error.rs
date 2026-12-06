//! OpenChat 协议结构化错误码与错误响应契约。
//!
//! 驿站 HTTP 错误响应必须仅返回脱敏的结构化错误码，严禁携带密文、正文、用户标识或来源 IP。

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 传输层冻结的结构化错误码（`snake_case` 序列化）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// 节点磁盘高水位或信箱/邀请配额耗尽（绝不挤掉已承诺保留的未到期信封）。
    QuotaExceeded,
    /// 触发请求速率限制。
    RateLimited,
    /// 同一 `(mailbox_handle, delivery_id)` 出现不同密文摘要冲突（409）。
    ConflictPayload,
    /// 缺失认证头、签名无效、令牌格式错误或令牌已被撤销。
    Unauthorized,
    /// 令牌范围、节点绑定、信箱绑定、设备绑定或副本清理凭据不匹配（403）。
    ForbiddenScope,
    /// 信封或能力令牌已超过固定到期时间（410）。
    Expired,
    /// 节点本地时钟不可信或校验失败（503）。
    ClockUntrusted,
    /// 单封密文体积超过节点或令牌允许上限（413）。
    PayloadTooLarge,
    /// 请求字段、版本号、长度声明、游标或时间窗口非法（400）。
    InvalidRequest,
    /// 节点内部持久层或未知故障（500）。
    InternalError,
}

impl ErrorCode {
    /// 返回与该错误码对应的标准 HTTP 状态码。
    pub const fn http_status(self) -> u16 {
        match self {
            Self::QuotaExceeded => 507,
            Self::RateLimited => 429,
            Self::ConflictPayload => 409,
            Self::Unauthorized => 401,
            Self::ForbiddenScope => 403,
            Self::Expired => 410,
            Self::ClockUntrusted => 503,
            Self::PayloadTooLarge => 413,
            Self::InvalidRequest => 400,
            Self::InternalError => 500,
        }
    }

    /// 判断客户端在收到此错误码时，是否属于可退避重试的暂时性故障。
    pub const fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::QuotaExceeded | Self::RateLimited | Self::ClockUntrusted | Self::InternalError
        )
    }
}

/// 驿站统一 JSON 错误响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiErrorResponse {
    pub error_code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl ApiErrorResponse {
    pub fn new(error_code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            error_code,
            message: message.into(),
            retry_after_secs: None,
            request_id: None,
        }
    }

    pub fn with_retry_after(mut self, secs: u64) -> Self {
        self.retry_after_secs = Some(secs);
        self
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }
}

/// 协议层本地校验与加解密/签名验证错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("不支持的协议版本: {0}")]
    UnsupportedVersion(u8),

    #[error("字段 `{field}` 非法: {reason}")]
    InvalidField { field: &'static str, reason: String },

    #[error("密文大小超出限制: 实际 {actual} 字节，上限 {max} 字节")]
    PayloadTooLarge { actual: usize, max: usize },

    #[error("密文长度声明不一致: 声明 {declared} 字节，解码后 {actual} 字节")]
    PayloadLengthMismatch { declared: usize, actual: usize },

    #[error("信封已过期: expires_at_ms={expires_at_ms}, now_ms={now_ms}")]
    EnvelopeExpired { expires_at_ms: u64, now_ms: u64 },

    #[error(
        "信封到期时间超出合法时钟窗口: expires_at_ms={expires_at_ms}, max_allowed_ms={max_allowed_ms}"
    )]
    ExpiryOutOfWindow {
        expires_at_ms: u64,
        max_allowed_ms: u64,
    },

    #[error("本地时钟不可信: now_ms={now_ms}")]
    ClockUntrusted { now_ms: u64 },

    #[error("认证凭据无效或缺失: {0}")]
    Unauthorized(String),

    #[error("能力令牌已被撤销: token_id={0}")]
    TokenRevoked(String),

    #[error("能力令牌已过期: expires_at_ms={expires_at_ms}, now_ms={now_ms}")]
    TokenExpired { expires_at_ms: u64, now_ms: u64 },

    #[error("能力范围或绑定关系不匹配: {0}")]
    ForbiddenScope(String),

    #[error("数字签名校验失败: {0}")]
    InvalidSignature(String),

    #[error("路由版本回滚被拒绝: 收到 version={received}，当前已接受 version={last_accepted}")]
    RouteVersionRollback { received: u64, last_accepted: u64 },

    #[error("身份指纹与公钥不匹配")]
    FingerprintMismatch,

    #[error("群人数（含待处理邀请预留名额）超出上限 {max}: 当前 {attempted}")]
    GroupCapacityExceeded { attempted: usize, max: usize },

    #[error("序列化或编码错误: {0}")]
    Encoding(String),
}

impl ProtocolError {
    /// 将协议校验错误映射为标准外层 Wire `ErrorCode`。
    pub fn to_error_code(&self) -> ErrorCode {
        match self {
            Self::PayloadTooLarge { .. } => ErrorCode::PayloadTooLarge,
            Self::EnvelopeExpired { .. } | Self::TokenExpired { .. } => ErrorCode::Expired,
            Self::ClockUntrusted { .. } => ErrorCode::ClockUntrusted,
            Self::Unauthorized(_) | Self::TokenRevoked(_) | Self::InvalidSignature(_) => {
                ErrorCode::Unauthorized
            }
            Self::ForbiddenScope(_) => ErrorCode::ForbiddenScope,
            Self::UnsupportedVersion(_)
            | Self::InvalidField { .. }
            | Self::PayloadLengthMismatch { .. }
            | Self::ExpiryOutOfWindow { .. }
            | Self::RouteVersionRollback { .. }
            | Self::FingerprintMismatch
            | Self::GroupCapacityExceeded { .. }
            | Self::Encoding(_) => ErrorCode::InvalidRequest,
        }
    }
}
