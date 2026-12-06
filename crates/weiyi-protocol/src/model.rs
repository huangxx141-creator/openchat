//! 共享领域模型枚举、单调投递状态机、群人数上限与发送时冻结收件人快照。
//!
//! 严格范围约束：仅覆盖单聊与群聊（最多 20 人），绝不包含朋友圈、已读回执、群主转让或扩展功能。

use serde::{Deserialize, Serialize};

use crate::constants::MAX_GROUP_MEMBERS;
use crate::error::ProtocolError;

/// 会话类型（首版仅两种：单聊、群聊）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationKind {
    Direct,
    Group,
}

/// 单条消息在发送方本机的投递状态（严格对应客户端中文文案与单调升级规则）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDeliveryState {
    /// 本地发送队列尚未外投 → UI 文案：“待发送”
    Pending,
    /// 至少一个有权收件驿站已持久接纳 → UI 文案：“已寄存”
    RelayAccepted,
    /// 已收到有效端到端对端持久落库凭证 → UI 文案：“对方设备已收到”（群聊显示 `X/Y 台成员设备已收到`）
    DeviceDelivered,
    /// 可恢复外投失败（限流、暂不可达、满配额等）→ UI 文案：“暂未寄存”
    RetryableFailure,
    /// 超过 7 天仍未收到端到端持久凭证 → UI 文案：“未确认送达”
    ExpiredUnconfirmed,
    /// 本地存储空间不足导致落库失败 → UI 文案：“空间不足，尚未保存”
    StorageFull,
}

impl MessageDeliveryState {
    /// 单调状态迁移合并函数：
    /// - `DeviceDelivered` 为终态（不可被迟到的 `RelayAccepted` / `Pending` / `RetryableFailure` / `ExpiredUnconfirmed` 降级）。
    /// - 迟到的有效端到端回执允许将 `ExpiredUnconfirmed` / `RelayAccepted` / `Pending` / `RetryableFailure` 升级至 `DeviceDelivered`。
    /// - `StorageFull` 仅在本地重试落库成功后才会从 `Pending` 重新进入流转。
    pub const fn merge_transition(self, incoming: Self) -> Self {
        match (self, incoming) {
            // 终态锁定：绝不可降级
            (Self::DeviceDelivered, _) => Self::DeviceDelivered,
            // 任何状态下收到有效端到端已保存回执，立即升至终态
            (_, Self::DeviceDelivered) => Self::DeviceDelivered,
            // 已寄存后不被迟到的待发送或可重试失败覆盖；但可因 7 天到期转入未确认送达
            (Self::RelayAccepted, Self::ExpiredUnconfirmed) => Self::ExpiredUnconfirmed,
            (Self::RelayAccepted, _) => Self::RelayAccepted,
            // 已过期未确认不被迟到的节点接纳覆盖（只有有效端到端回执可将其升级到 DeviceDelivered）
            (Self::ExpiredUnconfirmed, _) => Self::ExpiredUnconfirmed,
            // 其他状态接受新状态
            (Self::Pending | Self::RetryableFailure | Self::StorageFull, next) => next,
        }
    }

    /// 返回单聊气泡标准中文文案（逐字对齐产品规格）。
    pub const fn direct_display_label(self) -> &'static str {
        match self {
            Self::Pending => "待发送",
            Self::RelayAccepted => "已寄存",
            Self::DeviceDelivered => "对方设备已收到",
            Self::RetryableFailure => "暂未寄存",
            Self::ExpiredUnconfirmed => "未确认送达",
            Self::StorageFull => "空间不足，尚未保存",
        }
    }
}

/// 单个收件设备在群消息冻结快照中的投递状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplicaDeliveryState {
    /// 待寄存
    Pending,
    /// 已寄存（至少一个目标收件节点已持久接纳）
    RelayAccepted,
    /// 设备已收到（已收到该目标设备定向发回的端到端已保存回执）
    DeviceDelivered,
    /// 暂未寄存（可重试错误）
    RetryableFailure,
    /// 到期未确认
    ExpiredUnconfirmed,
}

impl ReplicaDeliveryState {
    /// 单个收件设备的单调状态迁移：已收到永不退回，迟到有效回执可从到期未确认升级为设备已收到。
    pub const fn merge_transition(self, incoming: Self) -> Self {
        match (self, incoming) {
            (Self::DeviceDelivered, _) => Self::DeviceDelivered,
            (_, Self::DeviceDelivered) => Self::DeviceDelivered,
            (Self::RelayAccepted, Self::ExpiredUnconfirmed) => Self::ExpiredUnconfirmed,
            (Self::RelayAccepted, _) => Self::RelayAccepted,
            (Self::ExpiredUnconfirmed, _) => Self::ExpiredUnconfirmed,
            (Self::Pending | Self::RetryableFailure, next) => next,
        }
    }

    pub const fn detail_display_label(self) -> &'static str {
        match self {
            Self::Pending => "待寄存",
            Self::RelayAccepted => "已寄存",
            Self::DeviceDelivered => "设备已收到",
            Self::RetryableFailure => "暂未寄存",
            Self::ExpiredUnconfirmed => "到期未确认",
        }
    }
}

/// 群成员角色（首版不支持群主转让）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberRole {
    Owner,
    Member,
}

/// 群成员状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberState {
    Active,
    /// 普通成员已发起退群：本机立即禁发停提醒，等待群主提交 EpochCommit 移除。
    LeavePending,
    /// 群主已提交移除并切换 Epoch，成员正式退出（保留本地历史，不可发不可解新文）。
    Left,
    /// 被群主移除（保留本地历史，不可发不可解新文）。
    Removed,
}

/// 群邀请或加友邀请状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InviteState {
    Pending,
    Accepted,
    Rejected,
    Cancelled,
    Expired,
}

/// 联系人信任状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactTrustState {
    /// 双方完成核验并建立双设备 MLS 会话。
    Verified,
    /// 检测到对方身份指纹变更，自动暂停发送直至用户人工重新核验。
    IdentityChanged,
    /// 已拉黑（阻止新私聊，不删除对方已存记录，不退出共同群）。
    Blocked,
}

/// 发送时冻结的单个收件设备快照条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipientSnapshotEntry {
    pub identity_id: String,
    pub device_id: String,
    pub state: ReplicaDeliveryState,
    pub updated_at_ms: u64,
}

/// 发送时冻结的收件人设备快照（`RecipientSnapshot`）。
///
/// 不变量：
/// - 冻结时自动排除发送者自身设备；
/// - 一旦冻结，后续加人、退群、移人绝不可增删改写该历史消息的分母集合。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipientSnapshot {
    pub message_id: String,
    pub conversation_id: String,
    pub epoch: u64,
    pub frozen_at_ms: u64,
    pub entries: Vec<RecipientSnapshotEntry>,
}

impl RecipientSnapshot {
    /// 按当前活跃成员设备列表冻结快照，强制排除 `sender_device_id` 并去重。
    pub fn freeze<I>(
        message_id: impl Into<String>,
        conversation_id: impl Into<String>,
        epoch: u64,
        frozen_at_ms: u64,
        sender_device_id: &str,
        member_devices: I,
    ) -> Self
    where
        I: IntoIterator<Item = (String, String)>,
    {
        let mut entries = Vec::new();
        for (identity_id, device_id) in member_devices {
            if device_id == sender_device_id {
                continue;
            }
            if entries
                .iter()
                .any(|e: &RecipientSnapshotEntry| e.device_id == device_id)
            {
                continue;
            }
            entries.push(RecipientSnapshotEntry {
                identity_id,
                device_id,
                state: ReplicaDeliveryState::Pending,
                updated_at_ms: frozen_at_ms,
            });
        }
        Self {
            message_id: message_id.into(),
            conversation_id: conversation_id.into(),
            epoch,
            frozen_at_ms,
            entries,
        }
    }

    /// 仅按单调状态迁移更新已冻结分母内某台目标设备的状态；忽略不在冻结快照内的设备。
    pub fn apply_device_state(
        &mut self,
        device_id: &str,
        incoming: ReplicaDeliveryState,
        updated_at_ms: u64,
    ) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.device_id == device_id) {
            let next = entry.state.merge_transition(incoming);
            let changed = next != entry.state;
            entry.state = next;
            if changed {
                entry.updated_at_ms = updated_at_ms;
            }
            changed
        } else {
            false
        }
    }

    /// 返回 `(已确认送达设备数, 冻结分母设备总数)`。
    pub fn delivered_ratio(&self) -> (usize, usize) {
        let delivered = self
            .entries
            .iter()
            .filter(|e| e.state == ReplicaDeliveryState::DeviceDelivered)
            .count();
        (delivered, self.entries.len())
    }

    /// 生成符合 UI 规范的群消息送达摘要（绝不使用“全员已送达”或“已读”）。
    pub fn group_summary_label(&self) -> String {
        let (x, y) = self.delivered_ratio();
        format!("{x}/{y} 台成员设备已收到")
    }
}

/// 校验群人数硬上限：已加入活跃人数（含群主）+ 待处理邀请预留名额 + 本次新增邀请数 ≤ 20。
pub fn check_group_capacity(
    active_members: usize,
    pending_invites: usize,
    new_invites: usize,
) -> Result<(), ProtocolError> {
    let attempted = active_members
        .saturating_add(pending_invites)
        .saturating_add(new_invites);
    if attempted > MAX_GROUP_MEMBERS {
        return Err(ProtocolError::GroupCapacityExceeded {
            attempted,
            max: MAX_GROUP_MEMBERS,
        });
    }
    Ok(())
}
