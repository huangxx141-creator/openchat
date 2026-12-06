//! 驿站 HTTP `/v1` 传输层 Wire DTO 与校验函数。
//!
//! 严格冻结四个公开端点：
//! - `POST /v1/envelopes`
//! - `GET /v1/inbox?cursor=...&limit=...`
//! - `POST /v1/receipts`
//! - `GET /v1/health`
//!
//! 外层信封严格使用 `#[serde(deny_unknown_fields)]`，仅允许 `version`, `delivery_id`,
//! `mailbox_handle`, `expires_at_ms`, `payload_len`, `ciphertext_b64` 六个字段，
//! 严禁携带明文昵称、消息正文、业务消息 ID 或端到端送达凭证。

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::constants::{
    DEFAULT_INBOX_LIMIT, MAX_ENVELOPE_TTL_MS, MAX_INBOX_LIMIT, MAX_OPAQUE_ID_LEN,
    MIN_OPAQUE_ID_LEN, MIN_SANE_UNIX_EPOCH_MS, PROTOCOL_VERSION,
};
use crate::error::ProtocolError;

/// 校验不透明标识符格式（仅允许 ASCII 字母数字及 `-`, `_`, `:`，长度受限）。
pub fn validate_opaque_id(value: &str, field: &'static str) -> Result<(), ProtocolError> {
    if value.len() < MIN_OPAQUE_ID_LEN || value.len() > MAX_OPAQUE_ID_LEN {
        return Err(ProtocolError::InvalidField {
            field,
            reason: format!(
                "长度必须在 {MIN_OPAQUE_ID_LEN}..={MAX_OPAQUE_ID_LEN} 之间，实际 {}",
                value.len()
            ),
        });
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
    {
        return Err(ProtocolError::InvalidField {
            field,
            reason: "仅允许 ASCII 字母、数字以及 '-', '_', ':'".into(),
        });
    }
    Ok(())
}

/// 计算字节切片的 SHA-256 小写十六进制摘要。
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// 校验驿站本地 UTC 时钟是否处于可信区间。
pub fn validate_relay_clock(now_ms: u64) -> Result<(), ProtocolError> {
    if now_ms < MIN_SANE_UNIX_EPOCH_MS {
        return Err(ProtocolError::ClockUntrusted { now_ms });
    }
    Ok(())
}

/// 依据 7 天固定到期边界计算节点实际生效的 `effective_expires_at_ms`。
///
/// 规则：
/// 1. 若 `envelope_expires_at_ms <= accepted_at_ms`，判定已过期（`Expired`）。
/// 2. 计算 `cap = accepted_at_ms + 7d`。
/// 3. 若 `envelope_expires_at_ms > cap + max_future_skew_ms`，说明客户端声明时间远超窗口，拒绝（`InvalidRequest`）。
/// 4. 否则返回 `min(envelope_expires_at_ms, cap)`，且重投或搬运绝不续期。
pub fn compute_effective_expires_at_ms(
    envelope_expires_at_ms: u64,
    accepted_at_ms: u64,
    max_future_skew_ms: u64,
) -> Result<u64, ProtocolError> {
    validate_relay_clock(accepted_at_ms)?;
    if envelope_expires_at_ms <= accepted_at_ms {
        return Err(ProtocolError::EnvelopeExpired {
            expires_at_ms: envelope_expires_at_ms,
            now_ms: accepted_at_ms,
        });
    }
    let seven_day_cap = accepted_at_ms.saturating_add(MAX_ENVELOPE_TTL_MS);
    let max_allowed = seven_day_cap.saturating_add(max_future_skew_ms);
    if envelope_expires_at_ms > max_allowed {
        return Err(ProtocolError::ExpiryOutOfWindow {
            expires_at_ms: envelope_expires_at_ms,
            max_allowed_ms: max_allowed,
        });
    }
    Ok(envelope_expires_at_ms.min(seven_day_cap))
}

/// `POST /v1/envelopes` 请求体（外层不透明信封）。
///
/// 仅包含 6 个冻结字段，拒绝任何未知扩展明文字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostEnvelopeRequest {
    pub version: u8,
    pub delivery_id: String,
    pub mailbox_handle: String,
    pub expires_at_ms: u64,
    pub payload_len: usize,
    pub ciphertext_b64: String,
}

/// 经校验且解码后的信封摘要信息（供驿站持久化与幂等/冲突比对使用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedEnvelope {
    pub decoded_ciphertext: Vec<u8>,
    pub payload_sha256_hex: String,
}

impl PostEnvelopeRequest {
    /// 构造标准外层信封（自动编码 Base64 与计算 `payload_len`）。
    pub fn from_ciphertext(
        delivery_id: impl Into<String>,
        mailbox_handle: impl Into<String>,
        expires_at_ms: u64,
        ciphertext: &[u8],
    ) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            delivery_id: delivery_id.into(),
            mailbox_handle: mailbox_handle.into(),
            expires_at_ms,
            payload_len: ciphertext.len(),
            ciphertext_b64: STANDARD.encode(ciphertext),
        }
    }

    /// 校验外层信封字段、Base64 编码、体积上限与长度声明一致性，并返回密文字节与 SHA-256 摘要。
    /// 驿站严禁进一步解析 `decoded_ciphertext` 的业务内容。
    pub fn validate(&self, max_payload_bytes: usize) -> Result<ValidatedEnvelope, ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        validate_opaque_id(&self.delivery_id, "delivery_id")?;
        validate_opaque_id(&self.mailbox_handle, "mailbox_handle")?;
        if self.payload_len == 0 {
            return Err(ProtocolError::InvalidField {
                field: "payload_len",
                reason: "密文长度不能为 0".into(),
            });
        }
        if self.payload_len > max_payload_bytes {
            return Err(ProtocolError::PayloadTooLarge {
                actual: self.payload_len,
                max: max_payload_bytes,
            });
        }
        // 预先防膨胀检查：标准 Base64 编码长度上限约为 ceil(max/3)*4
        let max_b64_len = (max_payload_bytes.div_ceil(3)).saturating_mul(4);
        if self.ciphertext_b64.len() > max_b64_len {
            return Err(ProtocolError::PayloadTooLarge {
                actual: self.ciphertext_b64.len(),
                max: max_payload_bytes,
            });
        }
        let decoded =
            STANDARD
                .decode(&self.ciphertext_b64)
                .map_err(|_| ProtocolError::InvalidField {
                    field: "ciphertext_b64",
                    reason: "标准 Base64 解码失败".into(),
                })?;
        if decoded.len() != self.payload_len {
            return Err(ProtocolError::PayloadLengthMismatch {
                declared: self.payload_len,
                actual: decoded.len(),
            });
        }
        if decoded.len() > max_payload_bytes {
            return Err(ProtocolError::PayloadTooLarge {
                actual: decoded.len(),
                max: max_payload_bytes,
            });
        }
        let payload_sha256_hex = sha256_hex(&decoded);
        Ok(ValidatedEnvelope {
            decoded_ciphertext: decoded,
            payload_sha256_hex,
        })
    }
}

/// `POST /v1/envelopes` 接纳状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvelopeAcceptStatus {
    /// 首次持久写入成功。
    Accepted,
    /// 同 `(mailbox_handle, delivery_id)` 且密文 SHA-256 一致，幂等返回原接纳结果。
    DuplicateIdempotent,
    /// 该副本已被收件方签收清理且处于原到期前墓碑保护期，绝不重新入队复活。
    AlreadyAcknowledged,
}

/// `POST /v1/envelopes` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostEnvelopeResponse {
    pub version: u8,
    pub relay_id: String,
    pub delivery_id: String,
    pub mailbox_handle: String,
    pub status: EnvelopeAcceptStatus,
    pub accepted_at_ms: u64,
    pub effective_expires_at_ms: u64,
    /// 仅对该节点本副本有效的清理凭据（与收件方 `Ack` 能力令牌成对生效；已签收墓碑返回 `None`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ack_token: Option<String>,
}

/// `GET /v1/inbox` 查询参数。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetInboxQuery {
    #[serde(default)]
    pub cursor: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

impl GetInboxQuery {
    /// 解析有效分页游标与限制条数。
    pub fn normalized(&self) -> Result<(u64, u32), ProtocolError> {
        let cursor = self.cursor.unwrap_or(0);
        let limit = self.limit.unwrap_or(DEFAULT_INBOX_LIMIT);
        if limit == 0 || limit > MAX_INBOX_LIMIT {
            return Err(ProtocolError::InvalidField {
                field: "limit",
                reason: format!("limit 必须在 1..={MAX_INBOX_LIMIT} 之间，实际 {limit}"),
            });
        }
        Ok((cursor, limit))
    }
}

/// 收件箱分页返回的单条未过期信封项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboxItem {
    pub cursor: u64,
    pub version: u8,
    pub delivery_id: String,
    pub mailbox_handle: String,
    pub accepted_at_ms: u64,
    pub expires_at_ms: u64,
    pub payload_len: usize,
    pub ciphertext_b64: String,
    pub ack_token: String,
}

/// `GET /v1/inbox` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetInboxResponse {
    pub version: u8,
    pub relay_id: String,
    pub mailbox_handle: String,
    pub server_time_ms: u64,
    pub items: Vec<InboxItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<u64>,
    pub has_more: bool,
}

/// `POST /v1/receipts` 请求体（清理本节点本副本）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostReceiptRequest {
    pub version: u8,
    pub relay_id: String,
    pub mailbox_handle: String,
    pub delivery_id: String,
    pub ack_token: String,
}

impl PostReceiptRequest {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        validate_opaque_id(&self.relay_id, "relay_id")?;
        validate_opaque_id(&self.mailbox_handle, "mailbox_handle")?;
        validate_opaque_id(&self.delivery_id, "delivery_id")?;
        if self.ack_token.trim().is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "ack_token",
                reason: "ack_token 不能为空".into(),
            });
        }
        Ok(())
    }
}

/// 副本清理状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    /// 首次清理：已删除密文并写入防复活墓碑至原固定到期时间。
    Cleaned,
    /// 幂等清理：此前已完成清理且墓碑有效。
    AlreadyCleaned,
}

/// `POST /v1/receipts` 响应体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostReceiptResponse {
    pub version: u8,
    pub relay_id: String,
    pub mailbox_handle: String,
    pub delivery_id: String,
    pub status: ReceiptStatus,
    pub tombstone_until_ms: u64,
}

/// 驿站本地时钟健康状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClockHealth {
    Healthy,
    Untrusted,
}

/// 驿站整体服务健康状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    Ok,
    Degraded,
    ClockUntrusted,
}

/// `GET /v1/health` 响应体（仅脱敏聚合指标，严禁列出信箱、用户标识、IP 或推送令牌）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthResponse {
    pub status: HealthStatus,
    pub version: u8,
    pub relay_id: String,
    pub server_time_ms: u64,
    pub clock_health: ClockHealth,
    pub queued_envelopes: u64,
    pub queued_bytes: u64,
    pub rejected_total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oldest_envelope_age_ms: Option<u64>,
    pub reclaim_lag_ms: u64,
    pub quota_high_watermark_active: bool,
}
