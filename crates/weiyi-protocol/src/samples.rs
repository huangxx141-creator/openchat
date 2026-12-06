//! 协议标准 JSON 样本构造器（与 `docs/api-contract.md` 保持逐字段一致）。
//!
//! 供 `weiyi-relay`、`weiyi-core`、`weiyi-e2e` 与契约单测共同校验序列/反序列化兼容性。

use crate::constants::{MAX_ENVELOPE_TTL_MS, PROTOCOL_VERSION};
use crate::e2e::{E2eDeliveryReceipt, InnerBusinessPayload, InnerEnvelope, TextMessagePayload};
use crate::error::{ApiErrorResponse, ErrorCode};
use crate::model::ConversationKind;
use crate::wire::{
    ClockHealth, EnvelopeAcceptStatus, GetInboxResponse, HealthResponse, HealthStatus, InboxItem,
    PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest, PostReceiptResponse,
    ReceiptStatus,
};

/// 基准样本时间戳：2026-05-01T00:00:00Z（毫秒）。
pub const SAMPLE_NOW_MS: u64 = 1_777_593_600_000;

pub fn sample_post_envelope_request() -> PostEnvelopeRequest {
    PostEnvelopeRequest::from_ciphertext(
        "dlv_01JXYZ9A8B7C6D5E4F3G2H1J",
        "mbx_9f4c2a1e8d7b6c5a4f3e2d1c",
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS,
        b"opaque-mls-ciphertext-sample-bytes",
    )
}

pub fn sample_post_envelope_response() -> PostEnvelopeResponse {
    PostEnvelopeResponse {
        version: PROTOCOL_VERSION,
        relay_id: "relay-selfhost-n1".into(),
        delivery_id: "dlv_01JXYZ9A8B7C6D5E4F3G2H1J".into(),
        mailbox_handle: "mbx_9f4c2a1e8d7b6c5a4f3e2d1c".into(),
        status: EnvelopeAcceptStatus::Accepted,
        accepted_at_ms: SAMPLE_NOW_MS,
        effective_expires_at_ms: SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS,
        ack_token: Some("wyack1.1.example_hmac_tag_placeholder_for_doc".into()),
    }
}

pub fn sample_get_inbox_response() -> GetInboxResponse {
    let req = sample_post_envelope_request();
    GetInboxResponse {
        version: PROTOCOL_VERSION,
        relay_id: "relay-selfhost-n1".into(),
        mailbox_handle: req.mailbox_handle.clone(),
        server_time_ms: SAMPLE_NOW_MS + 1_000,
        items: vec![InboxItem {
            cursor: 42,
            version: PROTOCOL_VERSION,
            delivery_id: req.delivery_id,
            mailbox_handle: req.mailbox_handle,
            accepted_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: req.expires_at_ms,
            payload_len: req.payload_len,
            ciphertext_b64: req.ciphertext_b64,
            ack_token: "wyack1.1.example_hmac_tag_placeholder_for_doc".into(),
        }],
        next_cursor: Some(42),
        has_more: false,
    }
}

pub fn sample_post_receipt_request() -> PostReceiptRequest {
    PostReceiptRequest {
        version: PROTOCOL_VERSION,
        relay_id: "relay-selfhost-n1".into(),
        mailbox_handle: "mbx_9f4c2a1e8d7b6c5a4f3e2d1c".into(),
        delivery_id: "dlv_01JXYZ9A8B7C6D5E4F3G2H1J".into(),
        ack_token: "wyack1.1.example_hmac_tag_placeholder_for_doc".into(),
    }
}

pub fn sample_post_receipt_response() -> PostReceiptResponse {
    PostReceiptResponse {
        version: PROTOCOL_VERSION,
        relay_id: "relay-selfhost-n1".into(),
        mailbox_handle: "mbx_9f4c2a1e8d7b6c5a4f3e2d1c".into(),
        delivery_id: "dlv_01JXYZ9A8B7C6D5E4F3G2H1J".into(),
        status: ReceiptStatus::Cleaned,
        tombstone_until_ms: SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS,
    }
}

pub fn sample_health_response() -> HealthResponse {
    HealthResponse {
        status: HealthStatus::Ok,
        version: PROTOCOL_VERSION,
        relay_id: "relay-selfhost-n1".into(),
        server_time_ms: SAMPLE_NOW_MS + 2_000,
        clock_health: ClockHealth::Healthy,
        queued_envelopes: 12,
        queued_bytes: 18_432,
        rejected_total: 3,
        oldest_envelope_age_ms: Some(45_000),
        reclaim_lag_ms: 120,
        quota_high_watermark_active: false,
    }
}

pub fn sample_error_quota_exceeded() -> ApiErrorResponse {
    ApiErrorResponse::new(
        ErrorCode::QuotaExceeded,
        "relay storage high watermark reached; existing unexpired envelopes preserved",
    )
    .with_retry_after(60)
    .with_request_id("req_01JXYZ9Z8Y7X6W5V")
}

pub fn sample_inner_text_envelope() -> InnerEnvelope {
    InnerEnvelope::new(InnerBusinessPayload::TextMessage(TextMessagePayload {
        conversation_id: "conv_group_alpha_001".into(),
        conversation_kind: ConversationKind::Group,
        message_id: "msg_01JXYZ9M1N2P3Q4R5S6T".into(),
        sender_identity_id: "id_alice_001".into(),
        sender_device_id: "dev_alice_pixel8".into(),
        epoch: 3,
        sent_at_ms: SAMPLE_NOW_MS,
        body: "晚上七点老地方见\n记得带门禁卡 😊".into(),
    }))
}

pub fn sample_inner_delivery_receipt() -> InnerEnvelope {
    InnerEnvelope::new(InnerBusinessPayload::DeliveryReceipt(E2eDeliveryReceipt {
        conversation_id: "conv_group_alpha_001".into(),
        message_id: "msg_01JXYZ9M1N2P3Q4R5S6T".into(),
        epoch: 3,
        target_device_id: "dev_alice_pixel8".into(),
        receiver_identity_id: "id_bob_002".into(),
        receiver_device_id: "dev_bob_oneplus".into(),
        persisted_at_ms: SAMPLE_NOW_MS + 1_250,
    }))
}
