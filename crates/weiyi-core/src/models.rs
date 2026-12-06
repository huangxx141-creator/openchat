//! OpenChat 客户端领域实体模型、查询视图 DTO 与脱敏事件定义。
//!
//! 严格安全边界：
//! - 面向 UI/FFI 返回的任何公开结构体绝不包含明文 Ed25519 私钥或 SQLCipher 密钥；
//! - `CoreEvent` 面向通知预览时严禁包含聊天明文正文。

use serde::{Deserialize, Serialize};
use weiyi_protocol::{
    ContactTrustState, ConversationKind, InviteState, MemberRole, MemberState,
    MessageDeliveryState, ReplicaDeliveryState,
};

use crate::storage::KeystoreSecurityLevel;

/// 本机身份公开视图（绝不包含私钥）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityView {
    pub identity_id: String,
    pub device_id: String,
    pub display_name: String,
    pub identity_pubkey_b64: String,
    pub identity_fingerprint: String,
    pub safety_fingerprint: String,
    pub route_version: u64,
    pub keystore_security_level: KeystoreSecurityLevel,
    pub created_at_ms: u64,
}

/// 本地配置的收件驿站条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRelayConfig {
    pub relay_id: String,
    pub base_url: String,
    pub mailbox_handle: String,
    pub read_token: String,
    pub ack_token: String,
    pub contact_write_token: String,
    #[serde(default)]
    pub group_write_token: Option<String>,
    #[serde(default)]
    pub group_receipt_write_token: Option<String>,
    #[serde(default)]
    pub priority: u8,
    #[serde(default)]
    pub is_default_recommended: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// 面向 UI 展示的脱敏驿站状态视图（不回传敏感能力令牌明文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayStatusView {
    pub relay_id: String,
    pub base_url: String,
    pub mailbox_handle: String,
    pub priority: u8,
    pub is_default_recommended: bool,
    pub enabled: bool,
    pub last_healthy: Option<bool>,
    pub last_checked_ms: Option<u64>,
    pub last_error: Option<String>,
}

/// 临时邀请信箱配置（用于生成短时单次使用加友二维码/口令）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TempInviteRelayConfig {
    pub relay_id: String,
    pub base_url: String,
    pub mailbox_handle: String,
    pub read_token: String,
    pub write_token: String,
    pub ack_token: String,
}

/// 生成的本机加友邀请结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedContactInvite {
    pub invite_id: String,
    pub invite_code: String,
    pub safety_fingerprint: String,
    pub relay_summary: Vec<String>,
    pub expires_at_ms: u64,
}

/// 扫码或输入口令后的名片确认预览（离线也可解码验签，绝不打开外部 URL）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactInvitePreview {
    pub invite_id: String,
    pub inviter_display_name: String,
    pub inviter_identity_id: String,
    pub inviter_device_id: String,
    pub identity_fingerprint: String,
    pub safety_fingerprint: String,
    pub relay_urls: Vec<String>,
    pub expires_at_ms: u64,
    pub is_expired: bool,
    pub already_consumed: bool,
    pub already_contact: bool,
    pub fingerprint_changed: bool,
}

/// 联系人信息视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactView {
    pub identity_id: String,
    pub device_id: String,
    pub display_name: String,
    pub identity_pubkey_b64: String,
    pub identity_fingerprint: String,
    pub safety_fingerprint: String,
    pub trust_state: ContactTrustState,
    pub pending_new_safety_fingerprint: Option<String>,
    pub direct_conversation_id: Option<String>,
    pub created_at_ms: u64,
}

/// 待处理加友或入群邀请条目（联系人页单列展示）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingInviteView {
    pub invite_id: String,
    /// `contact_incoming` | `contact_outgoing` | `group_incoming` | `group_outgoing`
    pub kind: String,
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    pub peer_identity_id: Option<String>,
    pub peer_display_name: Option<String>,
    pub safety_fingerprint: Option<String>,
    pub state: InviteState,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

/// 会话列表条目（单聊与群聊混排）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub conversation_id: String,
    pub kind: ConversationKind,
    pub title: String,
    pub peer_identity_id: Option<String>,
    pub group_id: Option<String>,
    pub current_epoch: u64,
    pub unread_count: u64,
    pub last_message_preview: String,
    pub last_sender_name: String,
    pub last_activity_ms: u64,
    pub draft_preview: Option<String>,
    pub active_member_count: Option<usize>,
    pub local_member_state: Option<MemberState>,
    pub membership_change_unconfirmed: bool,
    pub needs_reinvite: bool,
}

/// 单条消息视图（用于会话分页与本地搜索结果）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageView {
    pub seq: i64,
    pub message_id: String,
    pub conversation_id: String,
    pub conversation_kind: ConversationKind,
    pub sender_identity_id: String,
    pub sender_device_id: String,
    pub sender_display_name: String,
    pub is_outgoing: bool,
    pub is_system: bool,
    pub epoch: u64,
    pub body: String,
    pub delivery_state: MessageDeliveryState,
    pub delivery_label: String,
    pub delivered_count: usize,
    pub total_recipients: usize,
    pub can_cancel: bool,
    pub can_resend_as_new: bool,
    pub expires_at_ms: u64,
    pub created_at_ms: u64,
}

/// 分页消息列表返回结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePage {
    pub conversation_id: String,
    pub items: Vec<MessageView>,
    pub oldest_seq: Option<i64>,
    pub has_more: bool,
}

/// 单个驿站副本的寄存状态详情。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayReplicaDetail {
    pub relay_id: String,
    pub relay_base_url: String,
    pub target_device_id: String,
    pub status: String,
    pub attempts: u32,
    pub accepted_at_ms: Option<u64>,
    pub effective_expires_at_ms: Option<u64>,
    pub last_error: Option<String>,
}

/// 群消息冻结收件人快照中的单台设备状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenRecipientDetail {
    pub identity_id: String,
    pub device_id: String,
    pub display_name: String,
    pub state: ReplicaDeliveryState,
    pub state_label: String,
    pub updated_at_ms: u64,
}

/// 消息投递详情（含 7 天寄存边界、双驿站副本状态与群冻结分母列表）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageDeliveryDetail {
    pub message_id: String,
    pub conversation_id: String,
    pub conversation_kind: ConversationKind,
    pub delivery_state: MessageDeliveryState,
    pub delivery_label: String,
    pub expires_at_ms: u64,
    pub degraded_single_relay: bool,
    pub recipients: Vec<FrozenRecipientDetail>,
    pub relay_replicas: Vec<RelayReplicaDetail>,
}

/// 群成员视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMemberView {
    pub identity_id: String,
    pub device_id: String,
    pub display_name: String,
    pub safety_fingerprint: String,
    pub role: MemberRole,
    pub state: MemberState,
    pub joined_epoch: u64,
}

/// 群详情视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupDetailView {
    pub group_id: String,
    pub conversation_id: String,
    pub group_name: String,
    pub owner_identity_id: String,
    pub is_local_owner: bool,
    pub current_epoch: u64,
    pub local_member_state: MemberState,
    pub can_send: bool,
    pub can_leave: bool,
    pub leave_disabled_reason: Option<String>,
    pub needs_reinvite: bool,
    pub active_member_count: usize,
    pub pending_invite_count: usize,
    pub max_members: usize,
    pub members: Vec<GroupMemberView>,
    pub pending_invites: Vec<PendingInviteView>,
}

/// 隐私设置（默认开启防截屏遮罩与隐藏通知正文）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacySettings {
    pub screenshot_shield_enabled: bool,
    pub hide_notification_preview: bool,
}

impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            screenshot_shield_enabled: true,
            hide_notification_preview: true,
        }
    }
}

/// 单次同步执行结果摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    pub offline: bool,
    pub outbox_accepted: usize,
    pub outbox_failed: usize,
    pub inbox_pulled: usize,
    pub inbox_committed: usize,
    pub inbox_deduplicated: usize,
    pub acks_sent: usize,
    pub group_ops_committed: usize,
    pub expired_marked: usize,
    pub degraded_single_relay: bool,
    pub relay_errors: Vec<String>,
}

/// 当前同步与网络健康状态视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatusView {
    pub offline: bool,
    pub pending_outbox_count: usize,
    pub healthy_relay_count: usize,
    pub total_relay_count: usize,
    pub degraded_single_relay: bool,
    pub all_relays_unreachable: bool,
    pub relays: Vec<RelayStatusView>,
}

/// 面向 UI/FFI 推送的脱敏领域事件（绝不包含私钥与通知明文正文）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum CoreEvent {
    /// 收到新消息（仅元数据，通知预览固定隐藏正文，防止系统通知泄露密文内容）。
    MessageReceived {
        conversation_id: String,
        message_id: String,
        conversation_kind: ConversationKind,
        sender_display_name: String,
        notification_title: String,
        notification_body: String,
    },
    /// 消息投递状态单调升级。
    DeliveryStateChanged {
        conversation_id: String,
        message_id: String,
        delivery_state: MessageDeliveryState,
        delivery_label: String,
        delivered_count: usize,
        total_recipients: usize,
    },
    /// 群成员或 Epoch 发生变更。
    GroupMembershipChanged {
        group_id: String,
        conversation_id: String,
        new_epoch: u64,
        summary: String,
    },
    /// 检测到联系人身份指纹变化，已自动暂停发送。
    IdentityFingerprintChanged {
        identity_id: String,
        display_name: String,
        new_safety_fingerprint: String,
    },
    /// 驿站健康或单站降级状态变化。
    RelayHealthChanged {
        relay_id: String,
        healthy: bool,
        degraded_single_relay: bool,
    },
    /// 加友或入群邀请状态变化。
    InviteUpdated {
        invite_id: String,
        kind: String,
        state: InviteState,
    },
}
