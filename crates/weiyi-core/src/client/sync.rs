//! 双驿站收发同步引擎、崩溃安全原子事务落库、幂等去重、未来 Epoch 缓存与 7 天到期扫描。
//!
//! 核心崩溃安全不变量：
//! - 接收侧：校验 → OpenMLS 解密/合并 → `inbox_dedup` 去重 → 写入新 MLS 状态 + 业务消息 +
//!   待发定向 E2E 回执任务 + 待发副本 ACK 记录，**全部在同一个 SQLCipher `BEGIN IMMEDIATE` 事务中提交**；
//! - 提交前绝不清理驿站副本；
//! - 提交后若进程在 ACK 前崩溃，重启后再次拉取同一副本将命中 `inbox_dedup`，
//!   绝不重复推进 OpenMLS 状态、绝不重复插消息、绝不增加未读，但会补发节点清理 ACK 与 E2E 回执；
//! - 群内定向已保存回执严格只发往原发送设备的 `group_receipt` 专用路由，绝不广播给其他群成员。

use std::collections::{HashMap, HashSet};

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use weiyi_protocol::{
    decode_ed25519_pubkey, decrypt_contact_accept_sensitive, derive_identity_fingerprint,
    sha256_hex, CapabilityClaims, CapabilityScope, CiphertextContainer, ContactTrustState,
    ContactVerifyAccept, ContactVerifyRequest, ConversationKind, E2eDeliveryReceipt,
    EnvelopeAcceptStatus, ErrorCode, GetInboxQuery, GroupChangeKind, GroupEpochCommitPayload,
    GroupInviteAcceptPayload, GroupInviteCancelPayload, GroupInviteRejectPayload,
    GroupLeaveRequestPayload, InboxItem, InnerBusinessPayload, InnerEnvelope, InviteState,
    MemberState, MessageDeliveryState, PostEnvelopeRequest, PostReceiptRequest,
    RelayRouteUpdatePayload, ReplicaDeliveryState, RouteUpdateScope, SignedGroupInvite,
    TextMessagePayload, WriteGrantKind, MAX_ENVELOPE_TTL_MS, PROTOCOL_VERSION,
};

use crate::client::groups::{mark_draft_membership_changed_if_present, PendingGroupOpPayload};
use crate::client::{
    conv_kind_to_str, delivery_state_to_str, enqueue_outbox_for_routes,
    enqueue_outbox_with_delivery_id,
    insert_system_event_message, load_local_identity, load_mls_bundle, load_peer_routes,
    member_state_to_str, new_opaque_id, replica_state_to_str, str_to_conv_kind,
    str_to_delivery_state, str_to_member_state, str_to_replica_state, str_to_trust_state,
    truncate_preview, verify_and_store_peer_routes, WeiYiClient,
};
use crate::error::{CoreError, CoreResult};
use crate::mls::{
    encrypt_application_message, join_mls_group_from_welcome, load_mls_group,
    peek_mls_message_epoch, process_mls_message, process_mls_message_from_verified_sender,
    MlsInboundOutcome,
};
use crate::models::{CoreEvent, SyncReport, SyncStatusView};
use crate::storage::Failpoint;
use crate::transport::RelayTransport;
use std::ops::{Deref,DerefMut};
use std::sync::{Mutex, MutexGuard};

// One SQLCipher/MLS owner. Only a transport call may release the lock; all
// statements, transactions and ratchet transitions stay on the serialized side.
pub(super) enum SyncSlot<'a> {
    Inline(&'a mut WeiYiClient),
    Shared(&'a Mutex<WeiYiClient>, Option<MutexGuard<'a, WeiYiClient>>),
}
impl Deref for SyncSlot<'_> {
    type Target = WeiYiClient;
    fn deref(&self) -> &Self::Target {
        match self {Self::Inline(c)=>c, Self::Shared(_, g)=>g.as_deref().expect("outside transport")}
    }
}
impl DerefMut for SyncSlot<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {Self::Inline(c)=>c, Self::Shared(_, g)=>g.as_deref_mut().expect("outside transport")}
    }
}
impl<'a> SyncSlot<'a> {
    pub(super) fn shared(m: &'a Mutex<WeiYiClient>, generation:u64) -> CoreResult<Self> {
        let guard=m.lock().map_err(|_|CoreError::InvalidState("本地会话已关闭".into()))?;
        if guard.io_generation!=generation {return Err(CoreError::InvalidState("旧同步请求已取消".into()));}
        Ok(Self::Shared(m, Some(guard)))
    }
    pub(super) fn network<T>(&mut self, call: impl FnOnce(&dyn RelayTransport)->T) -> CoreResult<T> {
        let generation=self.io_generation;
        let transport=self.transport.clone();
        if let Self::Shared(m,guard)=self {
            drop(guard.take());
            let result=call(transport.as_ref());
            *guard=Some(m.lock().map_err(|_|CoreError::InvalidState("本地会话已关闭".into()))?);
            if self.io_generation!=generation {return Err(CoreError::InvalidState("同步已中止，配置或会话已变化".into()));}
            Ok(result)
        } else { Ok(call(transport.as_ref())) }
    }
}

/// 单群未来 Epoch 乱序缓冲最大容量（防内存/磁盘放大）。
const MAX_FUTURE_BUFFER_PER_GROUP: i64 = 256;

impl WeiYiClient {
    /// 执行一轮完整收发同步：
    /// 1. 7 天到期扫描（离线亦生效）；
    /// 2. 群主挂起变更队列顺序恢复提交；
    /// 3. Outbox 既有密文外投（含双驿站副本补发）；
    /// 4. 挂起节点清理 ACK 补发；
    /// 5. 多驿站（含临时邀请信箱）拉取并崩溃安全原子落库；
    /// 6. 再次冲刷本轮新产生的定向 E2E 回执、群主提交与清理 ACK。
    pub fn sync_now(&mut self) -> CoreResult<SyncReport> {
        SyncSlot::Inline(self).run()
    }
    /// Used by the single mobile I/O worker; callers must not run overlapping sync rounds.
    pub fn sync_shared(client: &Mutex<Self>, generation:u64) -> CoreResult<SyncReport> {
        SyncSlot::shared(client,generation)?.run()
    }
}
impl SyncSlot<'_> {
    fn run(&mut self) -> CoreResult<SyncReport> {
        let mut report = SyncReport {
            offline: self.offline,
            ..Default::default()
        };

        // 1. 扫描 7 天固定到期边界（任何离线/在线状态下均有效，且绝不续期）
        report.expired_marked = self.sweep_expirations()?;

        if self.offline {
            return Ok(report);
        }

        // 2. 若本机是某些群的群主且重启前有未提交队列，先串行恢复提交
        report.group_ops_committed += self.process_pending_group_ops()?;

        // 3. 外投 Outbox 中已有密文（重启绝不重加密）
        self.materialize_route_pending_outbox()?;
        self.flush_outbox(&mut report)?;

        // 4. 补发上次可能遗留的副本清理 ACK
        self.flush_pending_acks(&mut report)?;

        // 5. 轮询全部启用驿站与未消费临时邀请信箱（单站掉线不影响其他站）
        let caught_up = self.pull_all_mailboxes(&mut report)?;

        // 6. 处理本轮新收到的群变更请求并外投新产生的定向回执与 Commit
        report.group_ops_committed += self.process_pending_group_ops()?;
        self.materialize_route_pending_outbox()?;
        self.flush_outbox(&mut report)?;
        self.flush_pending_acks(&mut report)?;

        // 7. 评估单站降级标志
        report.degraded_single_relay = self.compute_degraded_single_relay()?;

        // Transport failures are reported, not thrown. An OK SyncReport alone
        // is not proof that a permanent inbox could supply membership changes.
        self.group_send_sync_barrier = !caught_up;

        Ok(report)
    }
}

impl WeiYiClient {
    /// 将发送时因缺少群路由而暂存的原始密文恢复成真实驿站副本。
    /// 路由必须先经同步路径验签落库；恢复只重建外层投递记录，不重新加密或推进 MLS。
    fn materialize_route_pending_outbox(&mut self) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let mut parked = Vec::new();
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT outbox_id, delivery_id, message_id, conversation_id, frame_kind,
                        target_identity_id, target_device_id, is_receipt_route,
                        ciphertext_blob, expires_at_ms
                FROM outbox AS o
                WHERE o.status = 'route_pending' AND o.expires_at_ms > ?1
                  AND o.conversation_id IN (
                      SELECT conversation_id FROM conversations WHERE kind = 'group'
                  )
                  AND EXISTS (
                      SELECT 1 FROM signed_relay_routes AS s
                      WHERE s.owner_identity_id = o.target_identity_id
                        AND s.owner_device_id = o.target_device_id
                        AND s.route_kind = CASE
                            WHEN o.is_receipt_route != 0 THEN 'group_receipt'
                            ELSE 'group'
                        END
                  )
                ORDER BY o.rowid ASC
                LIMIT 100",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)? != 0,
                    r.get::<_, Vec<u8>>(8)?,
                    r.get::<_, i64>(9)? as u64,
                ))
            })?;
            for row in rows {
                parked.push(row?);
            }
        }

        for (
            outbox_id,
            delivery_id,
            message_id,
            conversation_id,
            frame_kind,
            target_identity_id,
            target_device_id,
            is_receipt_route,
            ciphertext_blob,
            expires_at_ms,
        ) in parked
        {
            let Some(target_identity_id) = target_identity_id else {
                continue;
            };
            let route_kind = if is_receipt_route {
                "group_receipt"
            } else {
                "group"
            };
            let Some(routes) = load_peer_routes(
                self.db.conn(),
                &target_identity_id,
                &target_device_id,
                route_kind,
            )? else {
                continue;
            };

            let tx = self
                .db
                .conn_mut()
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            enqueue_outbox_with_delivery_id(
                &tx,
                &delivery_id,
                message_id.as_deref(),
                &conversation_id,
                &frame_kind,
                Some(&target_identity_id),
                &target_device_id,
                &routes.payload.relays,
                is_receipt_route,
                &ciphertext_blob,
                expires_at_ms,
                now_ms,
            )?;
            tx.execute(
                "DELETE FROM outbox WHERE outbox_id = ?1 AND status = 'route_pending'",
                params![outbox_id],
            )?;
            tx.commit()?;
        }
        Ok(())
    }

    /// 返回当前离线状态、待发队列数与各驿站健康状态汇总。
    pub fn get_sync_status(&self) -> CoreResult<SyncStatusView> {
        let relays = self.list_relays()?;
        let enabled: Vec<_> = relays.iter().filter(|r| r.enabled).collect();
        let total = enabled.len();
        let healthy = enabled
            .iter()
            .filter(|r| r.last_healthy.unwrap_or(false))
            .count();
        let any_checked = enabled.iter().any(|r| r.last_checked_ms.is_some());
        let pending_outbox_count: i64 = self.db.conn().query_row(
            "SELECT COUNT(*) FROM outbox WHERE status IN ('pending', 'failed_retryable', 'route_pending')",
            [],
            |r| r.get(0),
        )?;
        let degraded_single =
            self.compute_degraded_single_relay()? || (total >= 2 && healthy > 0 && healthy < total);
        let all_unreachable = self.offline || total == 0 || (any_checked && healthy == 0);

        Ok(SyncStatusView {
            offline: self.offline,
            pending_outbox_count: pending_outbox_count as usize,
            healthy_relay_count: healthy,
            total_relay_count: total,
            degraded_single_relay: degraded_single,
            all_relays_unreachable: all_unreachable,
            relays,
        })
    }

    fn compute_degraded_single_relay(&self) -> CoreResult<bool> {
        // 若存在同一条消息既有已接纳副本又有未接纳副本，视为单站降级寄存
        let degraded_msgs: i64 = self.db.conn().query_row(
            "SELECT COUNT(*) FROM (
                SELECT message_id
                FROM outbox
                WHERE message_id IS NOT NULL
                GROUP BY message_id
                HAVING SUM(CASE WHEN status = 'accepted' THEN 1 ELSE 0 END) > 0
                   AND SUM(CASE WHEN status IN ('pending', 'failed_retryable') THEN 1 ELSE 0 END) > 0
             )",
            [],
            |r| r.get(0),
        )?;
        Ok(degraded_msgs > 0)
    }

    /// 扫描全部超过 7 天固定到期边界且未确认送达的条目，单调转入 `ExpiredUnconfirmed`。
    pub fn sweep_expirations(&mut self) -> CoreResult<usize> {
        let now_ms = self.now_ms();
        let mut changed_events = Vec::new();
        let mut marked = 0usize;

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 1. Outbox 超期项停止重试（绝不续期）
        tx.execute(
            "UPDATE outbox SET status = 'expired', updated_at_ms = ?1
             WHERE status IN ('pending', 'failed_retryable', 'route_pending') AND expires_at_ms <= ?1",
            params![now_ms as i64],
        )?;

        // 2. 冻结快照内超期未收到回执的设备单调转入 ExpiredUnconfirmed（已收到绝不降级）
        tx.execute(
            "UPDATE recipient_snapshots
             SET state = 'expired_unconfirmed', updated_at_ms = ?1
             WHERE state NOT IN ('device_delivered', 'expired_unconfirmed')
               AND message_id IN (
                   SELECT message_id FROM messages
                   WHERE is_outgoing = 1 AND is_system = 0 AND expires_at_ms <= ?1
               )",
            params![now_ms as i64],
        )?;

        // 3. 发送侧消息超期无确认凭证单调转入 ExpiredUnconfirmed（终态 DeviceDelivered 永不降级）
        let mut expired_msgs = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT message_id, conversation_id, conversation_kind
                 FROM messages
                 WHERE is_outgoing = 1 AND is_system = 0
                   AND delivery_state NOT IN ('device_delivered', 'expired_unconfirmed')
                   AND expires_at_ms <= ?1",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    str_to_conv_kind(&r.get::<_, String>(2)?),
                ))
            })?;
            for item in rows {
                expired_msgs.push(item?);
            }
        }
        for (msg_id, conv_id, conv_kind) in expired_msgs {
            // 若群消息已有部分设备送达但仍未全到，且总分母已全部达到才算 DeviceDelivered；否则标 ExpiredUnconfirmed
            let (delivered, total) = count_snapshot_delivery(&tx, &msg_id)?;
            if total > 0 && delivered == total {
                tx.execute(
                    "UPDATE messages SET delivery_state = 'device_delivered', updated_at_ms = ?1
                     WHERE message_id = ?2",
                    params![now_ms as i64, &msg_id],
                )?;
                continue;
            }
            tx.execute(
                "UPDATE messages SET delivery_state = 'expired_unconfirmed', updated_at_ms = ?1
                 WHERE message_id = ?2",
                params![now_ms as i64, &msg_id],
            )?;
            marked += 1;
            let label = match conv_kind {
                ConversationKind::Direct => MessageDeliveryState::ExpiredUnconfirmed
                    .direct_display_label()
                    .to_string(),
                ConversationKind::Group => {
                    if delivered > 0 {
                        format!("{delivered}/{total} 台成员设备已收到")
                    } else {
                        "未确认送达".into()
                    }
                }
            };
            changed_events.push(CoreEvent::DeliveryStateChanged {
                conversation_id: conv_id,
                message_id: msg_id,
                delivery_state: MessageDeliveryState::ExpiredUnconfirmed,
                delivery_label: label,
                delivered_count: delivered,
                total_recipients: total,
            });
        }

        // 4. 未来 Epoch 缓冲跨 7 天补不齐 Commit：标记需群主重新邀请，绝不降级明文
        let mut stale_groups = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT group_id FROM future_epoch_buffer WHERE expires_at_ms <= ?1",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], |r| r.get::<_, String>(0))?;
            for item in rows {
                stale_groups.push(item?);
            }
        }
        if !stale_groups.is_empty() {
            tx.execute(
                "DELETE FROM future_epoch_buffer WHERE expires_at_ms <= ?1",
                params![now_ms as i64],
            )?;
            for gid in stale_groups {
                tx.execute(
                    "UPDATE groups SET needs_reinvite = 1, updated_at_ms = ?1 WHERE group_id = ?2",
                    params![now_ms as i64, &gid],
                )?;
                tx.execute(
                    "UPDATE conversations SET needs_reinvite = 1 WHERE group_id = ?1",
                    params![&gid],
                )?;
            }
        }

        // 5. 过期未处理邀请自动标记 expired
        tx.execute(
            "UPDATE invites SET state = 'expired', updated_at_ms = ?1
             WHERE state = 'pending' AND expires_at_ms <= ?1",
            params![now_ms as i64],
        )?;

        tx.commit()?;

        for ev in changed_events {
            self.push_event(ev);
        }
        Ok(marked)
    }

}
impl SyncSlot<'_> {
    fn flush_outbox(&mut self, report: &mut SyncReport) -> CoreResult<()> {
        let now_ms = self.now_ms();
        struct OutboxRow {
            outbox_id: String,
            delivery_id: String,
            message_id: Option<String>,
            conversation_id: String,
            frame_kind: String,
            target_device_id: String,
            relay_id: String,
            relay_base_url: String,
            mailbox_handle: String,
            write_token: String,
            is_receipt_route: bool,
            ciphertext_blob: Vec<u8>,
            expires_at_ms: u64,
        }

        let mut rows_vec = Vec::new();
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT outbox_id, delivery_id, message_id, conversation_id, frame_kind,
                        target_device_id, relay_id, relay_base_url, mailbox_handle,
                        write_token, is_receipt_route, ciphertext_blob, expires_at_ms
                 FROM outbox
                 WHERE status IN ('pending', 'failed_retryable') AND expires_at_ms > ?1
                 ORDER BY rowid ASC",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], |r| {
                Ok(OutboxRow {
                    outbox_id: r.get(0)?,
                    delivery_id: r.get(1)?,
                    message_id: r.get(2)?,
                    conversation_id: r.get(3)?,
                    frame_kind: r.get(4)?,
                    target_device_id: r.get(5)?,
                    relay_id: r.get(6)?,
                    relay_base_url: r.get(7)?,
                    mailbox_handle: r.get(8)?,
                    write_token: r.get(9)?,
                    is_receipt_route: r.get::<_, i64>(10)? != 0,
                    ciphertext_blob: r.get(11)?,
                    expires_at_ms: r.get::<_, i64>(12)? as u64,
                })
            })?;
            for item in rows {
                rows_vec.push(item?);
            }
        }

        for row in rows_vec {
            // 严禁利用群回执专用令牌发送普通聊天消息（防护客户端被错误配置或越权滥用）
            if row.message_id.is_some()
                && (row.is_receipt_route || token_is_group_receipt_grant(&row.write_token))
            {
                self.db.conn().execute(
                    "UPDATE outbox SET status = 'failed_permanent', last_error = ?1, updated_at_ms = ?2
                     WHERE outbox_id = ?3",
                    params![
                        "禁止通过群回执专用路由发送普通聊天消息",
                        now_ms as i64,
                        &row.outbox_id,
                    ],
                )?;
                report.outbox_failed += 1;
                continue;
            }

            let req = PostEnvelopeRequest::from_ciphertext(
                &row.delivery_id,
                &row.mailbox_handle,
                row.expires_at_ms,
                &row.ciphertext_blob,
            );

            // Recheck the batched row after other network waits and make the
            // hand-off durable before cancellation can race an in-flight POST.
            if self.db.conn().execute(
                "UPDATE outbox SET attempts = attempts + 1 WHERE outbox_id = ?1
                 AND status IN ('pending','failed_retryable') AND expires_at_ms > ?2",
                params![&row.outbox_id,self.now_ms() as i64],
            )? == 0 { continue; }
            match self.network(|t| t.post_envelope(&row.relay_base_url, &row.write_token, &req))? {
                Ok(resp) => {
                    report.outbox_accepted += 1;
                    let tx = self
                        .db
                        .conn_mut()
                        .transaction_with_behavior(TransactionBehavior::Immediate)?;
                    tx.execute(
                        "UPDATE outbox
                         SET status = 'accepted',
                             accepted_at_ms = ?1, effective_expires_at_ms = ?2,
                             last_error = NULL, updated_at_ms = ?3
                         WHERE outbox_id = ?4",
                        params![
                            resp.accepted_at_ms as i64,
                            resp.effective_expires_at_ms as i64,
                            now_ms as i64,
                            &row.outbox_id,
                        ],
                    )?;

                    let mut ev = None;
                    if let Some(msg_id) = &row.message_id {
                        // 对目标设备快照按单调迁移更新为 RelayAccepted（若已是 DeviceDelivered 绝不降级！）
                        let cur_rep: Option<String> = tx
                            .query_row(
                                "SELECT state FROM recipient_snapshots WHERE message_id = ?1 AND device_id = ?2",
                                params![msg_id, &row.target_device_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(cur_s) = cur_rep {
                            let next_rep = str_to_replica_state(&cur_s)
                                .merge_transition(ReplicaDeliveryState::RelayAccepted);
                            tx.execute(
                                "UPDATE recipient_snapshots SET state = ?1, updated_at_ms = ?2
                                 WHERE message_id = ?3 AND device_id = ?4",
                                params![
                                    replica_state_to_str(next_rep),
                                    now_ms as i64,
                                    msg_id,
                                    &row.target_device_id,
                                ],
                            )?;
                        }

                        // 对消息级状态按单调迁移更新为 RelayAccepted（已寄存）；终态 DeviceDelivered 永不退回！
                        let cur_msg_row: Option<(String, String)> = tx
                            .query_row(
                                "SELECT delivery_state, conversation_kind FROM messages WHERE message_id = ?1",
                                params![msg_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        if let Some((cur_msg_s, kind_s)) = cur_msg_row {
                            let cur_st = str_to_delivery_state(&cur_msg_s);
                            let next_st =
                                cur_st.merge_transition(MessageDeliveryState::RelayAccepted);
                            if next_st != cur_st {
                                tx.execute(
                                    "UPDATE messages SET delivery_state = ?1, updated_at_ms = ?2
                                     WHERE message_id = ?3",
                                    params![delivery_state_to_str(next_st), now_ms as i64, msg_id,],
                                )?;
                                let (delivered, total) = count_snapshot_delivery(&tx, msg_id)?;
                                let label = format_state_label(
                                    str_to_conv_kind(&kind_s),
                                    next_st,
                                    delivered,
                                    total,
                                );
                                ev = Some(CoreEvent::DeliveryStateChanged {
                                    conversation_id: row.conversation_id.clone(),
                                    message_id: msg_id.clone(),
                                    delivery_state: next_st,
                                    delivery_label: label,
                                    delivered_count: delivered,
                                    total_recipients: total,
                                });
                            }
                        }
                    }

                    // 若驿站回报 AlreadyAcknowledged，亦保持 accepted 不再重投
                    let _ = matches!(
                        resp.status,
                        EnvelopeAcceptStatus::Accepted
                            | EnvelopeAcceptStatus::DuplicateIdempotent
                            | EnvelopeAcceptStatus::AlreadyAcknowledged
                    );
                    tx.commit()?;
                    if let Some(e) = ev {
                        self.push_event(e);
                    }
                }
                Err(err) => {
                    report.outbox_failed += 1;
                    report.relay_errors.push(format!(
                        "outbox({}) -> {}: {err}",
                        row.frame_kind, row.relay_id
                    ));
                    let next_obx_status = if err.error_code() == Some(ErrorCode::Expired) {
                        "expired"
                    } else if err.is_retryable() {
                        "failed_retryable"
                    } else {
                        "failed_permanent"
                    };

                    let tx = self
                        .db
                        .conn_mut()
                        .transaction_with_behavior(TransactionBehavior::Immediate)?;
                    tx.execute(
                        "UPDATE outbox
                         SET status = ?1, last_error = ?2, updated_at_ms = ?3
                         WHERE outbox_id = ?4",
                        params![next_obx_status, err.to_string(), now_ms as i64, &row.outbox_id],
                    )?;

                    // 关键断言（T03/T06/T13）：只有在该消息没有任何一个驿站接纳时，才允许进入 RetryableFailure（绝不假报“已寄存”）
                    if let Some(msg_id) = &row.message_id {
                        let any_accepted: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM outbox WHERE message_id = ?1 AND status = 'accepted'",
                            params![msg_id],
                            |r| r.get(0),
                        )?;
                        if any_accepted == 0 {
                            let cur_s: Option<String> = tx
                                .query_row(
                                    "SELECT delivery_state FROM messages WHERE message_id = ?1",
                                    params![msg_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if let Some(s) = cur_s {
                                let incoming = if next_obx_status == "expired" {
                                    MessageDeliveryState::ExpiredUnconfirmed
                                } else {
                                    MessageDeliveryState::RetryableFailure
                                };
                                let next_st = str_to_delivery_state(&s).merge_transition(incoming);
                                tx.execute(
                                    "UPDATE messages SET delivery_state = ?1, updated_at_ms = ?2
                                     WHERE message_id = ?3",
                                    params![delivery_state_to_str(next_st), now_ms as i64, msg_id],
                                )?;
                            }
                        }
                    }
                    tx.commit()?;
                }
            }
        }
        Ok(())
    }

    fn flush_pending_acks(&mut self, report: &mut SyncReport) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let mut pending = Vec::new();
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT relay_id, mailbox_handle, delivery_id, relay_base_url, ack_token, ack_bearer
                 FROM replica_receipts
                 WHERE status = 'pending'",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })?;
            for item in rows {
                pending.push(item?);
            }
        }

        for (relay_id, mailbox, delivery_id, base_url, ack_token, ack_bearer) in pending {
            let req = PostReceiptRequest {
                version: PROTOCOL_VERSION,
                relay_id: relay_id.clone(),
                mailbox_handle: mailbox.clone(),
                delivery_id: delivery_id.clone(),
                ack_token,
            };
            match self.network(|t| t.post_receipt(&base_url, &ack_bearer, &req))? {
                Ok(_) => {
                    self.db.conn().execute(
                        "UPDATE replica_receipts
                         SET status = 'acked', attempts = attempts + 1, updated_at_ms = ?1
                         WHERE relay_id = ?2 AND mailbox_handle = ?3 AND delivery_id = ?4",
                        params![now_ms as i64, &relay_id, &mailbox, &delivery_id],
                    )?;
                    report.acks_sent += 1;
                }
                Err(err) => {
                    self.db.conn().execute(
                        "UPDATE replica_receipts
                         SET attempts = attempts + 1, updated_at_ms = ?1
                         WHERE relay_id = ?2 AND mailbox_handle = ?3 AND delivery_id = ?4",
                        params![now_ms as i64, &relay_id, &mailbox, &delivery_id],
                    )?;
                    report
                        .relay_errors
                        .push(format!("ack({relay_id}/{delivery_id}): {err}"));
                }
            }
        }
        Ok(())
    }

    fn pull_all_mailboxes(&mut self, report: &mut SyncReport) -> CoreResult<bool> {
        let now_ms = self.now_ms();
        struct MailboxTarget {
            relay_id: String,
            base_url: String,
            mailbox_handle: String,
            read_token: String,
            ack_bearer: String,
            is_temp_invite: bool,
        }

        let mut targets = Vec::new();
        let mut seen = HashSet::new();

        for r in self.load_enabled_relays()? {
            let key = (r.relay_id.clone(), r.mailbox_handle.clone());
            if seen.insert(key) {
                targets.push(MailboxTarget {
                    relay_id: r.relay_id,
                    base_url: r.base_url,
                    mailbox_handle: r.mailbox_handle,
                    read_token: r.read_token,
                    ack_bearer: r.ack_token,
                    is_temp_invite: false,
                });
            }
        }

        // 同时轮询尚未消费且未过期的临时邀请信箱
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT relay_id, base_url, mailbox_handle, read_token, ack_token
                 FROM temp_invite_mailboxes
                 WHERE consumed = 0 AND expires_at_ms > ?1",
            )?;
            let rows = stmt.query_map(params![now_ms as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;
            for item in rows {
                let (relay_id, base_url, mailbox_handle, read_token, ack_bearer) = item?;
                let key = (relay_id.clone(), mailbox_handle.clone());
                if seen.insert(key) {
                    targets.push(MailboxTarget {
                        relay_id,
                        base_url,
                        mailbox_handle,
                        read_token,
                        ack_bearer,
                        is_temp_invite: true,
                    });
                }
            }
        }

        let mut caught_up = false;
        for target in targets {
            let mut cursor: u64 = self
                .db
                .conn()
                .query_row(
                    "SELECT cursor FROM inbox_cursors WHERE relay_id = ?1 AND mailbox_handle = ?2",
                    params![&target.relay_id, &target.mailbox_handle],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .map(|v| v as u64)
                .unwrap_or(0);

            loop {
                let page_start = cursor;
                let resp = match self.network(|t| t.get_inbox(
                    &target.base_url,
                    &target.read_token,
                    GetInboxQuery {
                        cursor: Some(cursor),
                        limit: Some(100),
                    },
                ))? {
                    Ok(r) => {
                        if !target.is_temp_invite {
                            let _ = self.db.conn().execute(
                                "UPDATE local_relays SET last_healthy = 1, last_checked_ms = ?1, last_error = NULL
                                 WHERE relay_id = ?2",
                                params![now_ms as i64, &target.relay_id],
                            );
                        }
                        r
                    }
                    Err(err) => {
                        if !target.is_temp_invite {
                            let _ = self.db.conn().execute(
                                "UPDATE local_relays SET last_healthy = 0, last_checked_ms = ?1, last_error = ?2
                                 WHERE relay_id = ?3",
                                params![now_ms as i64, err.to_string(), &target.relay_id],
                            );
                        }
                        report
                            .relay_errors
                            .push(format!("inbox({}): {err}", target.relay_id));
                        break;
                    }
                };

                if resp.items.is_empty() {
                    caught_up |= !target.is_temp_invite && !resp.has_more;
                    break;
                }

                for item in &resp.items {
                    report.inbox_pulled += 1;
                    // 本地二次校验 7 天到期：已过期信封直接跳过不落库
                    if item.expires_at_ms <= self.now_ms() {
                        cursor = cursor.max(item.cursor);
                        continue;
                    }

                    let dedup_hit = self.process_inbox_item_atomic(
                        &target.relay_id,
                        &target.base_url,
                        &target.ack_bearer,
                        item,
                    )?;

                    if dedup_hit {
                        report.inbox_deduplicated += 1;
                    } else {
                        report.inbox_committed += 1;
                    }

                    // 崩溃点 T02-b：本地 SQLCipher 已提交，但在发节点清理 ACK 前中止进程！
                    if self.failpoint == Failpoint::AfterCommitBeforeAck {
                        return Err(CoreError::FailpointTriggered(
                            "after_commit_before_ack".into(),
                        ));
                    }

                    // 提交成功后向当前驿站发送本节点本副本清理 ACK（不阻塞因单站临时故障）
                    let receipt_req = PostReceiptRequest {
                        version: PROTOCOL_VERSION,
                        relay_id: target.relay_id.clone(),
                        mailbox_handle: item.mailbox_handle.clone(),
                        delivery_id: item.delivery_id.clone(),
                        ack_token: item.ack_token.clone(),
                    };
                    match self.network(|t| t.post_receipt(
                        &target.base_url,
                        &target.ack_bearer,
                        &receipt_req,
                    ))? {
                        Ok(_) => {
                            let _ = self.db.conn().execute(
                                "UPDATE replica_receipts SET status = 'acked', attempts = attempts + 1, updated_at_ms = ?1
                                 WHERE relay_id = ?2 AND mailbox_handle = ?3 AND delivery_id = ?4",
                                params![
                                    self.now_ms() as i64,
                                    &target.relay_id,
                                    &item.mailbox_handle,
                                    &item.delivery_id,
                                ],
                            );
                            report.acks_sent += 1;
                            // 只有事务提交且清理 ACK 成功后才推进本地拉取游标
                            cursor = cursor.max(item.cursor);
                            let _ = self.db.conn().execute(
                                "INSERT INTO inbox_cursors (relay_id, mailbox_handle, cursor)
                                 VALUES (?1, ?2, ?3)
                                 ON CONFLICT(relay_id, mailbox_handle) DO UPDATE SET cursor = excluded.cursor",
                                params![&target.relay_id, &target.mailbox_handle, cursor as i64],
                            );
                        }
                        Err(err) => {
                            report.relay_errors.push(format!(
                                "ack({}/{}): {err}",
                                target.relay_id, item.delivery_id
                            ));
                        }
                    }
                }

                if !resp.has_more {
                    caught_up |= !target.is_temp_invite;
                    break;
                }
                if cursor == page_start {
                    break;
                }
            }
        }
        Ok(caught_up)
    }
}

impl WeiYiClient {
    /// 单条入站密文的崩溃安全同库原子事务处理。
    ///
    /// 返回 `Ok(true)` 表示命中 `inbox_dedup`（重复副本：不重复推进 MLS、不重复插消息、不增加未读，但已登记补发 ACK）；
    /// 返回 `Ok(false)` 表示首次原子提交完成。
    fn process_inbox_item_atomic(
        &mut self,
        relay_id: &str,
        relay_base_url: &str,
        ack_bearer: &str,
        item: &InboxItem,
    ) -> CoreResult<bool> {
        let now_ms = self.now_ms();
        let raw_bytes = STANDARD
            .decode(&item.ciphertext_b64)
            .map_err(|e| CoreError::Codec(format!("入站信封 Base64 解码失败: {e}")))?;
        let payload_sha = sha256_hex(&raw_bytes);

        let mut pending_events = Vec::new();
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 1. 去重表前置检查（delivery_id 或完全相同密文哈希均命中去重，防止双站 N1/N2 重复副本推进 MLS！）
        let already_committed: Option<(Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT conversation_id, message_id FROM inbox_dedup
                 WHERE delivery_id = ?1 OR payload_sha256 = ?2
                 LIMIT 1",
                params![&item.delivery_id, &payload_sha],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        if already_committed.is_some() {
            // 命中已提交去重表：绝不推进 OpenMLS、绝不插消息、绝不增加未读，但登记本节点本副本待发 ACK！
            tx.execute(
                "INSERT INTO replica_receipts (
                    relay_id, mailbox_handle, delivery_id, relay_base_url,
                    ack_token, ack_bearer, status, attempts, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, ?7)
                 ON CONFLICT(relay_id, mailbox_handle, delivery_id) DO UPDATE SET
                    ack_token = excluded.ack_token,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    relay_id,
                    &item.mailbox_handle,
                    &item.delivery_id,
                    relay_base_url,
                    &item.ack_token,
                    ack_bearer,
                    now_ms as i64,
                ],
            )?;
            tx.commit()?;
            return Ok(true);
        }

        // 模拟本地空间不足（T05）：在提交前失败回滚，绝不发成功回执、绝不清理节点副本！
        if self.failpoint == Failpoint::SimulateStorageFull {
            return Err(CoreError::StorageFull(
                "空间不足，尚未保存（入站落库失败，未发回执）".into(),
            ));
        }

        let container: CiphertextContainer = serde_json::from_slice(&raw_bytes)
            .map_err(|e| CoreError::Codec(format!("反序列化 CiphertextContainer 失败: {e}")))?;

        let mut committed_conv_id: Option<String> = None;
        let mut committed_msg_id: Option<String> = None;

        match container {
            CiphertextContainer::ContactVerifyRequest(req) => {
                handle_contact_verify_request_in_tx(
                    &tx,
                    &req,
                    now_ms,
                    self.allow_insecure_localhost,
                    &mut pending_events,
                )?;
            }
            CiphertextContainer::ContactVerifyAccept(accept) => {
                committed_conv_id = handle_contact_verify_accept_in_tx(
                    &tx,
                    &accept,
                    now_ms,
                    self.allow_insecure_localhost,
                    &mut pending_events,
                )?;
            }
            CiphertextContainer::MlsWelcome {
                mls_welcome_b64, ..
            } => {
                committed_conv_id =
                    handle_mls_welcome_in_tx(&tx, &mls_welcome_b64, now_ms, &mut pending_events)?;
                // 新入群后尝试冲刷可能先于 Welcome 到达的未来 Epoch 缓冲
                if let Some(gid) = lookup_group_id_by_conv(&tx, committed_conv_id.as_deref())? {
                    drain_future_epoch_buffer_in_tx(
                        &tx,
                        &gid,
                        now_ms,
                        self.allow_insecure_localhost,
                        &mut pending_events,
                    )?;
                }
            }
            CiphertextContainer::MlsCommit {
                group_id_hint_b64,
                epoch,
                mls_commit_b64,
            } => {
                committed_conv_id = handle_mls_commit_in_tx(
                    &tx,
                    &group_id_hint_b64,
                    epoch,
                    &mls_commit_b64,
                    &item.delivery_id,
                    item.expires_at_ms,
                    now_ms,
                    self.allow_insecure_localhost,
                    &mut pending_events,
                )?;
            }
            CiphertextContainer::MlsApplication {
                group_id_hint_b64,
                mls_message_b64,
            } => {
                let (cid, mid) = handle_mls_application_in_tx(
                    &tx,
                    &group_id_hint_b64,
                    &mls_message_b64,
                    &item.delivery_id,
                    item.expires_at_ms,
                    now_ms,
                    self.allow_insecure_localhost,
                    &mut pending_events,
                )?;
                committed_conv_id = cid;
                committed_msg_id = mid;
            }
        }

        // 2. 在同一事务内写入 inbox_dedup 与 replica_receipts(pending)
        tx.execute(
            "INSERT INTO inbox_dedup (
                delivery_id, mailbox_handle, payload_sha256, conversation_id,
                message_id, committed_at_ms, expires_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                &item.delivery_id,
                &item.mailbox_handle,
                &payload_sha,
                &committed_conv_id,
                &committed_msg_id,
                now_ms as i64,
                item.expires_at_ms as i64,
            ],
        )?;
        tx.execute(
            "INSERT INTO replica_receipts (
                relay_id, mailbox_handle, delivery_id, relay_base_url,
                ack_token, ack_bearer, status, attempts, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, ?7)
             ON CONFLICT(relay_id, mailbox_handle, delivery_id) DO UPDATE SET
                ack_token = excluded.ack_token,
                updated_at_ms = excluded.updated_at_ms",
            params![
                relay_id,
                &item.mailbox_handle,
                &item.delivery_id,
                relay_base_url,
                &item.ack_token,
                ack_bearer,
                now_ms as i64,
            ],
        )?;

        // 崩溃点 T02-a：解密与写入均已执行但尚未 COMMIT 时终止！
        // Drop 事务将原封不动回滚 OpenMLS 状态、消息、dedup 与回执 Outbox！
        if self.failpoint == Failpoint::BeforeCommit {
            drop(tx);
            return Err(CoreError::FailpointTriggered("before_commit".into()));
        }

        // 3. 原子提交（OpenMLS 新状态 + 业务消息 + inbox_dedup + 定向 E2E 回执 Outbox 一起持久化）
        tx.commit().map_err(|e| {
            let core_err = CoreError::Db(e);
            if core_err.is_storage_full() {
                CoreError::StorageFull("空间不足，尚未保存".into())
            } else {
                core_err
            }
        })?;

        for ev in pending_events {
            self.push_event(ev);
        }
        Ok(false)
    }
}

// =========================================================================
// 入站各类密文帧的事务内处理器
// =========================================================================

fn handle_contact_verify_request_in_tx(
    tx: &Connection,
    req: &ContactVerifyRequest,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    // 验签并核对发出过此 invite_id 且未被消费、未过期
    if req.verify(now_ms, allow_insecure_localhost).is_err() {
        return Ok(());
    }
    let orig_row: Option<(String, i64)> = tx
        .query_row(
            "SELECT state, expires_at_ms FROM invites
             WHERE invite_id = ?1 AND kind = 'contact_outgoing_code'",
            params![&req.invite_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((orig_state, orig_exp)) = orig_row else {
        // 未知邀请号，直接忽略（防陌生人注入）
        return Ok(());
    };
    if orig_state != "pending" || now_ms >= orig_exp as u64 {
        return Ok(());
    }

    let peer_vk = decode_ed25519_pubkey(&req.requester_identity_pubkey_b64)?;
    let peer_fp = derive_identity_fingerprint(&peer_vk.to_bytes());
    let peer_id = format!("id_{}", &peer_fp[..24]);
    let incoming_id = new_opaque_id("creq");
    let json = serde_json::to_string(req).map_err(|e| CoreError::Codec(e.to_string()))?;

    tx.execute(
        "INSERT INTO invites (
            invite_id, kind, group_id, peer_identity_id, peer_device_id,
            peer_display_name, peer_pubkey_b64, payload_json, state,
            created_at_ms, expires_at_ms, updated_at_ms
         ) VALUES (?1, 'contact_incoming', NULL, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?7)",
        params![
            &incoming_id,
            &peer_id,
            &req.requester_device_id,
            "待核验联系人",
            &req.requester_identity_pubkey_b64,
            json,
            now_ms as i64,
            orig_exp,
        ],
    )?;

    events.push(CoreEvent::InviteUpdated {
        invite_id: incoming_id,
        kind: "contact_incoming".into(),
        state: InviteState::Pending,
    });
    Ok(())
}

fn handle_contact_verify_accept_in_tx(
    tx: &Connection,
    accept: &ContactVerifyAccept,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<Option<String>> {
    // 严格按我们先前扫描并记录的 contact_outgoing 邀请中的原始公钥验签（防中间人掉包）
    let orig_row: Option<(String, String)> = tx
        .query_row(
            "SELECT peer_pubkey_b64, state FROM invites
             WHERE invite_id = ?1 AND kind = 'contact_outgoing'",
            params![&accept.invite_id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get(1)?,
                ))
            },
        )
        .optional()?;
    let Some((expected_pub_b64, orig_state)) = orig_row else {
        return Ok(None);
    };
    if orig_state != "pending" {
        return Ok(None);
    }
    let expected_vk = decode_ed25519_pubkey(&expected_pub_b64)?;
    if accept
        .verify(&expected_vk.to_bytes(), now_ms, allow_insecure_localhost)
        .is_err()
    {
        return Ok(None);
    }

    let me = load_local_identity(tx)?;
    let sensitive = decrypt_contact_accept_sensitive(&me.contact_hpke_secret, accept)?;

    let welcome_bytes = STANDARD
        .decode(&sensitive.mls_welcome_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let mls_group = join_mls_group_from_welcome(tx, &welcome_bytes)?;
    let epoch = mls_group.epoch().as_u64();
    let mls_gid_b64 = STANDARD.encode(mls_group.group_id().as_slice());

    let peer_fp = derive_identity_fingerprint(&expected_vk.to_bytes());
    let peer_id = format!("id_{}", &peer_fp[..24]);

    verify_and_store_peer_routes(
        tx,
        &peer_id,
        &expected_vk.to_bytes(),
        "direct",
        &sensitive.relay_routes,
        now_ms,
        allow_insecure_localhost,
    )?;

    tx.execute(
        "INSERT OR IGNORE INTO conversations (
            conversation_id, kind, title, peer_identity_id, group_id,
            mls_group_id_b64, current_epoch, unread_count,
            last_message_preview, last_sender_name, last_activity_ms, created_at_ms
         ) VALUES (?1, 'direct', ?2, ?3, NULL, ?4, ?5, 0, '', '', ?6, ?6)",
        params![
            &accept.conversation_id,
            &sensitive.accepter_display_name,
            &peer_id,
            &mls_gid_b64,
            epoch as i64,
            now_ms as i64,
        ],
    )?;
    tx.execute(
        "INSERT INTO contacts (
            identity_id, device_id, display_name, identity_pubkey_b64,
            identity_fingerprint, trust_state, direct_conversation_id,
            created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, 'verified', ?6, ?7, ?7)
         ON CONFLICT(identity_id) DO UPDATE SET
            device_id = excluded.device_id,
            display_name = excluded.display_name,
            trust_state = 'verified',
            direct_conversation_id = excluded.direct_conversation_id,
            updated_at_ms = excluded.updated_at_ms",
        params![
            &peer_id,
            &accept.accepter_device_id,
            &sensitive.accepter_display_name,
            &accept.accepter_identity_pubkey_b64,
            &peer_fp,
            &accept.conversation_id,
            now_ms as i64,
        ],
    )?;
    tx.execute(
        "UPDATE invites SET state = 'accepted', updated_at_ms = ?1 WHERE invite_id = ?2",
        params![now_ms as i64, &accept.invite_id],
    )?;
    let _ = insert_system_event_message(
        tx,
        &accept.conversation_id,
        ConversationKind::Direct,
        epoch,
        &format!(
            "已与 {} 完成安全核验并建立加密会话",
            sensitive.accepter_display_name
        ),
        now_ms,
    )?;

    events.push(CoreEvent::InviteUpdated {
        invite_id: accept.invite_id.clone(),
        kind: "contact_outgoing".into(),
        state: InviteState::Accepted,
    });
    Ok(Some(accept.conversation_id.clone()))
}

fn handle_mls_welcome_in_tx(
    tx: &Connection,
    mls_welcome_b64: &str,
    now_ms: u64,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<Option<String>> {
    let me = load_local_identity(tx)?;
    let welcome_bytes = STANDARD
        .decode(mls_welcome_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let mls_group = match join_mls_group_from_welcome(tx, &welcome_bytes) {
        Ok(g) => g,
        Err(_) => return Ok(None), // 非发给本机 KeyPackage 的 Welcome 直接忽略
    };

    let gid_bytes = mls_group.group_id().as_slice();
    let group_id = String::from_utf8_lossy(gid_bytes).to_string();
    let mls_gid_b64 = STANDARD.encode(gid_bytes);
    let epoch = mls_group.epoch().as_u64();

    // 查本机是否确实接受过该群的签名邀请（严防未经同意被强拉进群！）
    let invite_row: Option<(String, String)> = tx
        .query_row(
            "SELECT payload_json, state FROM invites
             WHERE group_id = ?1 AND kind = 'group_incoming' AND state = 'accepted'
             ORDER BY updated_at_ms DESC LIMIT 1",
            params![&group_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((inv_json, _)) = invite_row else {
        return Err(CoreError::PermissionDenied(
            "未曾同意该群邀请，拒绝加入未授权群组".into(),
        ));
    };
    let signed_inv: SignedGroupInvite =
        serde_json::from_str(&inv_json).map_err(|e| CoreError::Codec(e.to_string()))?;

    let existing_conv: Option<String> = tx
        .query_row(
            "SELECT conversation_id FROM groups WHERE group_id = ?1",
            params![&group_id],
            |r| r.get(0),
        )
        .optional()?;
    let conv_id = existing_conv.unwrap_or_else(|| new_opaque_id("conv_grp"));

    tx.execute(
        "INSERT OR IGNORE INTO conversations (
            conversation_id, kind, title, peer_identity_id, group_id,
            mls_group_id_b64, current_epoch, unread_count,
            last_message_preview, last_sender_name, last_activity_ms, created_at_ms
         ) VALUES (?1, 'group', ?2, NULL, ?3, ?4, ?5, 0, '', '', ?6, ?6)",
        params![
            &conv_id,
            &signed_inv.payload.group_name,
            &group_id,
            &mls_gid_b64,
            epoch as i64,
            now_ms as i64,
        ],
    )?;
    tx.execute(
        "INSERT INTO groups (
            group_id, conversation_id, group_name, owner_identity_id, owner_device_id,
            current_epoch, local_member_state, needs_reinvite, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', 0, ?7, ?7)
         ON CONFLICT(group_id) DO UPDATE SET
            current_epoch = excluded.current_epoch,
            local_member_state = 'active',
            needs_reinvite = 0,
            updated_at_ms = excluded.updated_at_ms",
        params![
            &group_id,
            &conv_id,
            &signed_inv.payload.group_name,
            &signed_inv.payload.owner_identity_id,
            &signed_inv.payload.owner_device_id,
            epoch as i64,
            now_ms as i64,
        ],
    )?;

    // 将邀请摘要映射为已知昵称表
    let mut name_hints: HashMap<String, String> = signed_inv
        .payload
        .member_summary
        .into_iter()
        .map(|h| (h.identity_id, h.display_name))
        .collect();
    name_hints.insert(me.identity_id.clone(), me.display_name.clone());

    // 同步当前 OpenMLS 棘轮树里的所有成员至 group_members（绝不自动写入 contacts！）
    for member in mls_group.members() {
        if let openmls::prelude::CredentialType::Basic = member.credential.credential_type() {
            if let Ok(basic) = openmls::prelude::BasicCredential::try_from(member.credential) {
                let ident_str = String::from_utf8_lossy(basic.identity()).to_string();
                let (mem_id, mem_dev) = match ident_str.split_once(':') {
                    Some((a, b)) => (a.to_string(), b.to_string()),
                    None => (ident_str.clone(), ident_str),
                };
                let pub_b64 = STANDARD.encode(member.signature_key.as_slice());
                let display_name = name_hints
                    .get(&mem_id)
                    .cloned()
                    .or_else(|| lookup_contact_name(tx, &mem_id))
                    .unwrap_or_else(|| short_member_label(&mem_id));
                let role = if mem_id == signed_inv.payload.owner_identity_id {
                    "owner"
                } else {
                    "member"
                };
                tx.execute(
                    "INSERT INTO group_members (
                        group_id, identity_id, device_id, display_name, identity_pubkey_b64,
                        role, state, joined_epoch, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, ?8)
                     ON CONFLICT(group_id, identity_id) DO UPDATE SET
                        device_id = excluded.device_id,
                        display_name = excluded.display_name,
                        identity_pubkey_b64 = excluded.identity_pubkey_b64,
                        state = 'active',
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        &group_id,
                        &mem_id,
                        &mem_dev,
                        &display_name,
                        &pub_b64,
                        role,
                        epoch as i64,
                        now_ms as i64,
                    ],
                )?;
            }
        }
    }

    let summary = format!("已加入群聊「{}」", signed_inv.payload.group_name);
    let _ = insert_system_event_message(
        tx,
        &conv_id,
        ConversationKind::Group,
        epoch,
        &summary,
        now_ms,
    )?;
    events.push(CoreEvent::GroupMembershipChanged {
        group_id,
        conversation_id: conv_id.clone(),
        new_epoch: epoch,
        summary,
    });
    Ok(Some(conv_id))
}

#[allow(clippy::too_many_arguments)]
fn handle_mls_commit_in_tx(
    tx: &Connection,
    group_id_hint_b64: &str,
    commit_epoch: u64,
    mls_commit_b64: &str,
    delivery_id: &str,
    expires_at_ms: u64,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<Option<String>> {
    let conv_row: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT conversation_id, group_id FROM conversations WHERE mls_group_id_b64 = ?1",
            params![group_id_hint_b64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((conv_id, group_id_opt)) = conv_row else {
        // 若 Welcome 尚未乱序到达，先按 group_id_hint 缓存待 Welcome 入群后自动按序冲刷
        if let Ok(raw_gid) = STANDARD.decode(group_id_hint_b64) {
            let gid_str = String::from_utf8_lossy(&raw_gid).to_string();
            if gid_str.starts_with("grp_") {
                buffer_future_epoch_item(
                    tx,
                    &gid_str,
                    commit_epoch,
                    "mls_commit",
                    delivery_id,
                    &CiphertextContainer::MlsCommit {
                        group_id_hint_b64: group_id_hint_b64.to_string(),
                        epoch: commit_epoch,
                        mls_commit_b64: mls_commit_b64.to_string(),
                    },
                    now_ms,
                    expires_at_ms,
                )?;
            }
        }
        return Ok(None);
    };
    let gid_bytes = STANDARD
        .decode(group_id_hint_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let mut mls_group = load_mls_group(tx, &gid_bytes)?;
    let cur_epoch = mls_group.epoch().as_u64();

    // 乱序处理：收到未来 Epoch 的 Commit，有限缓存等待前置 Commit 补齐
    if commit_epoch > cur_epoch {
        if let Some(gid) = &group_id_opt {
            buffer_future_epoch_item(
                tx,
                gid,
                commit_epoch,
                "mls_commit",
                delivery_id,
                &CiphertextContainer::MlsCommit {
                    group_id_hint_b64: group_id_hint_b64.to_string(),
                    epoch: commit_epoch,
                    mls_commit_b64: mls_commit_b64.to_string(),
                },
                now_ms,
                expires_at_ms,
            )?;
        }
        return Ok(Some(conv_id));
    }
    // 旧 Epoch Commit 直接忽略拒收
    if commit_epoch < cur_epoch {
        return Ok(Some(conv_id));
    }

    let commit_bytes = STANDARD
        .decode(mls_commit_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let outcome = if let Some(group_id) = group_id_opt.as_deref() {
        let Some(expected_owner_identity) = verified_group_owner_mls_identity(tx, group_id)? else {
            // 群记录缺少已验证的群主账号/设备绑定时，不能让 MLS Commit 推进状态。
            return Ok(Some(conv_id));
        };
        process_mls_message_from_verified_sender(
            tx,
            &mut mls_group,
            &commit_bytes,
            &expected_owner_identity,
        )
    } else {
        process_mls_message(tx, &mut mls_group, &commit_bytes)
    };
    match outcome {
        Ok(MlsInboundOutcome::CommitMerged {
            new_epoch,
            self_removed,
        }) => {
            tx.execute(
                "UPDATE conversations SET current_epoch = ?1 WHERE conversation_id = ?2",
                params![new_epoch as i64, &conv_id],
            )?;
            if let Some(gid) = &group_id_opt {
                apply_post_commit_group_updates_in_tx(
                    tx,
                    gid,
                    &conv_id,
                    &mls_group,
                    new_epoch,
                    self_removed,
                    now_ms,
                    events,
                )?;
                if !self_removed {
                    // 顺序冲刷已缓存的后续 Epoch Commit 与消息（解决 T11 乱序到达！）
                    drain_future_epoch_buffer_in_tx(
                        tx,
                        gid,
                        now_ms,
                        allow_insecure_localhost,
                        events,
                    )?;
                }
            }
            Ok(Some(conv_id))
        }
        Ok(_) => Ok(Some(conv_id)),
        Err(_) => Ok(Some(conv_id)), // 无效/伪造/冲突 Commit 拒绝但不污染状态
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_post_commit_group_updates_in_tx(
    tx: &Connection,
    group_id: &str,
    conv_id: &str,
    mls_group: &openmls::prelude::MlsGroup,
    new_epoch: u64,
    self_removed: bool,
    now_ms: u64,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    let me = load_local_identity(tx)?;
    tx.execute(
        "UPDATE groups SET current_epoch = ?1, updated_at_ms = ?2 WHERE group_id = ?3",
        params![new_epoch as i64, now_ms as i64, group_id],
    )?;

    if self_removed {
        // 区分主动退群生效（Left）与被群主移除（Removed）；保留本地历史，彻底禁发禁解新文
        let prev_state_str: String = tx.query_row(
            "SELECT local_member_state FROM groups WHERE group_id = ?1",
            params![group_id],
            |r| r.get(0),
        )?;
        let final_state = if str_to_member_state(&prev_state_str) == MemberState::LeavePending {
            MemberState::Left
        } else {
            MemberState::Removed
        };
        tx.execute(
            "UPDATE groups SET local_member_state = ?1, updated_at_ms = ?2 WHERE group_id = ?3",
            params![member_state_to_str(final_state), now_ms as i64, group_id],
        )?;
        tx.execute(
            "UPDATE group_members SET state = ?1, updated_at_ms = ?2
             WHERE group_id = ?3 AND identity_id = ?4",
            params![
                member_state_to_str(final_state),
                now_ms as i64,
                group_id,
                &me.identity_id,
            ],
        )?;
        let summary = if final_state == MemberState::Left {
            "您已正式退出该群，本地历史已保留"
        } else {
            "您已被移出该群，本地历史已保留"
        };
        let _ = insert_system_event_message(
            tx,
            conv_id,
            ConversationKind::Group,
            new_epoch,
            summary,
            now_ms,
        )?;
        events.push(CoreEvent::GroupMembershipChanged {
            group_id: group_id.to_string(),
            conversation_id: conv_id.to_string(),
            new_epoch,
            summary: summary.into(),
        });
        return Ok(());
    }

    // 同步当前 OpenMLS 树中活跃成员：新增的写入，不在树中的标 removed
    let owner_id: String = tx.query_row(
        "SELECT owner_identity_id FROM groups WHERE group_id = ?1",
        params![group_id],
        |r| r.get(0),
    )?;
    let mut present_ids = HashSet::new();
    for member in mls_group.members() {
        if let openmls::prelude::CredentialType::Basic = member.credential.credential_type() {
            if let Ok(basic) = openmls::prelude::BasicCredential::try_from(member.credential) {
                let ident_str = String::from_utf8_lossy(basic.identity()).to_string();
                let (mem_id, mem_dev) = match ident_str.split_once(':') {
                    Some((a, b)) => (a.to_string(), b.to_string()),
                    None => (ident_str.clone(), ident_str),
                };
                present_ids.insert(mem_id.clone());
                let pub_b64 = STANDARD.encode(member.signature_key.as_slice());
                let display_name = lookup_member_or_contact_name(tx, group_id, &mem_id)
                    .unwrap_or_else(|| short_member_label(&mem_id));
                let role = if mem_id == owner_id {
                    "owner"
                } else {
                    "member"
                };
                tx.execute(
                    "INSERT INTO group_members (
                        group_id, identity_id, device_id, display_name, identity_pubkey_b64,
                        role, state, joined_epoch, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', ?7, ?8)
                     ON CONFLICT(group_id, identity_id) DO UPDATE SET
                        device_id = excluded.device_id,
                        identity_pubkey_b64 = excluded.identity_pubkey_b64,
                        state = CASE WHEN group_members.state = 'leave_pending' THEN 'leave_pending' ELSE 'active' END,
                        updated_at_ms = excluded.updated_at_ms",
                    params![
                        group_id,
                        &mem_id,
                        &mem_dev,
                        &display_name,
                        &pub_b64,
                        role,
                        new_epoch as i64,
                        now_ms as i64,
                    ],
                )?;
            }
        }
    }

    let existing_active: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT identity_id FROM group_members
             WHERE group_id = ?1 AND state IN ('active', 'leave_pending')",
        )?;
        let rows = stmt.query_map(params![group_id], |r| r.get::<_, String>(0))?;
        let mut v = Vec::new();
        for item in rows {
            v.push(item?);
        }
        v
    };
    for old_id in existing_active {
        if !present_ids.contains(&old_id) {
            tx.execute(
                "UPDATE group_members SET state = 'removed', updated_at_ms = ?1
                 WHERE group_id = ?2 AND identity_id = ?3",
                params![now_ms as i64, group_id, &old_id],
            )?;
        }
    }

    // 离线草稿保护：检测到成员变更且本群存在未发草稿时，标记发送前需确认！
    mark_draft_membership_changed_if_present(tx, conv_id)?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_mls_application_in_tx(
    tx: &Connection,
    group_id_hint_b64: &str,
    mls_message_b64: &str,
    delivery_id: &str,
    expires_at_ms: u64,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<(Option<String>, Option<String>)> {
    let conv_row: Option<(String, String, Option<String>)> = tx
        .query_row(
            "SELECT conversation_id, kind, group_id FROM conversations WHERE mls_group_id_b64 = ?1",
            params![group_id_hint_b64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((conv_id, kind_str, group_id_opt)) = conv_row else {
        // 若群 Welcome 尚未到达，先按消息头部 Epoch 有限缓存，待 Welcome 入群后自动冲刷
        if let (Ok(raw_gid), Ok(mls_bytes)) = (
            STANDARD.decode(group_id_hint_b64),
            STANDARD.decode(mls_message_b64),
        ) {
            let gid_str = String::from_utf8_lossy(&raw_gid).to_string();
            if gid_str.starts_with("grp_") {
                if let Ok(msg_epoch) = peek_mls_message_epoch(&mls_bytes) {
                    buffer_future_epoch_item(
                        tx,
                        &gid_str,
                        msg_epoch,
                        "mls_application",
                        delivery_id,
                        &CiphertextContainer::MlsApplication {
                            group_id_hint_b64: group_id_hint_b64.to_string(),
                            mls_message_b64: mls_message_b64.to_string(),
                        },
                        now_ms,
                        expires_at_ms,
                    )?;
                }
            }
        }
        return Ok((None, None));
    };

    let mls_bytes = STANDARD
        .decode(mls_message_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let gid_bytes = STANDARD
        .decode(group_id_hint_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let mut mls_group = load_mls_group(tx, &gid_bytes)?;
    let cur_epoch = mls_group.epoch().as_u64();

    // 若本机已离开或被移出该群，绝不再解密任何新消息（保留历史，拒收新文）
    if let Some(gid) = &group_id_opt {
        let local_state_str: String = tx.query_row(
            "SELECT local_member_state FROM groups WHERE group_id = ?1",
            params![gid],
            |r| r.get(0),
        )?;
        if matches!(
            str_to_member_state(&local_state_str),
            MemberState::Left | MemberState::Removed
        ) {
            return Ok((Some(conv_id), None));
        }
    }

    // 检查入站消息 Epoch（处理 T11 未来 Epoch 乱序到达 & 旧 Epoch 拒收）
    if let Ok(msg_epoch) = peek_mls_message_epoch(&mls_bytes) {
        if msg_epoch > cur_epoch {
            if let Some(gid) = &group_id_opt {
                buffer_future_epoch_item(
                    tx,
                    gid,
                    msg_epoch,
                    "mls_application",
                    delivery_id,
                    &CiphertextContainer::MlsApplication {
                        group_id_hint_b64: group_id_hint_b64.to_string(),
                        mls_message_b64: mls_message_b64.to_string(),
                    },
                    now_ms,
                    expires_at_ms,
                )?;
            }
            return Ok((Some(conv_id), None));
        }
        if msg_epoch < cur_epoch {
            // 旧 Epoch 密文严格拒收
            return Ok((Some(conv_id), None));
        }
    }

    let outcome = match group_id_opt.as_deref() {
        Some(group_id) => {
            let Some(expected_owner_identity) = verified_group_owner_mls_identity(tx, group_id)?
            else {
                return Ok((Some(conv_id), None));
            };
            process_mls_message_from_verified_sender(
                tx,
                &mut mls_group,
                &mls_bytes,
                &expected_owner_identity,
            )
        }
        None => process_mls_message(tx, &mut mls_group, &mls_bytes),
    };
    let outcome = match outcome {
        Ok(o) => o,
        Err(_) => return Ok((Some(conv_id), None)), // 无法解密/签名不符/被移除后密文，安全拒收
    };

    let MlsInboundOutcome::ApplicationMessage {
        sender_identity,
        epoch,
        plaintext,
    } = outcome
    else {
        return Ok((Some(conv_id), None));
    };

    let sender_ident_str = String::from_utf8_lossy(&sender_identity).to_string();
    let (auth_sender_id, auth_sender_dev) = match sender_ident_str.split_once(':') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (sender_ident_str.clone(), sender_ident_str),
    };

    let inner: InnerEnvelope =
        serde_json::from_slice(&plaintext).map_err(|e| CoreError::Codec(e.to_string()))?;
    inner.validate()?;

    let msg_id_out = dispatch_inner_business_payload_in_tx(
        tx,
        &conv_id,
        str_to_conv_kind(&kind_str),
        group_id_opt.as_deref(),
        group_id_hint_b64,
        &mut mls_group,
        &auth_sender_id,
        &auth_sender_dev,
        epoch,
        inner.payload,
        now_ms,
        allow_insecure_localhost,
        events,
    )?;

    Ok((Some(conv_id), msg_id_out))
}

#[allow(clippy::too_many_arguments)]
fn dispatch_inner_business_payload_in_tx(
    tx: &Connection,
    conv_id: &str,
    conv_kind: ConversationKind,
    group_id_opt: Option<&str>,
    mls_gid_b64: &str,
    mls_group: &mut openmls::prelude::MlsGroup,
    auth_sender_id: &str,
    auth_sender_dev: &str,
    epoch: u64,
    payload: InnerBusinessPayload,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<Option<String>> {
    let me = load_local_identity(tx)?;
    let bundle = load_mls_bundle(tx, &me)?;

    match payload {
        InnerBusinessPayload::TextMessage(msg) => {
            // 校验内层声明发送者与 MLS 密码学认证的发送者严格一致
            if msg.sender_identity_id != auth_sender_id || msg.sender_device_id != auth_sender_dev {
                return Ok(None);
            }
            // 拉黑隔离（T12）：仅单聊会话校验拉黑状态；共同群聊不受私聊拉黑影响！
            if conv_kind == ConversationKind::Direct {
                let trust: Option<String> = tx
                    .query_row(
                        "SELECT trust_state FROM contacts WHERE identity_id = ?1",
                        params![auth_sender_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if trust.as_deref().map(str_to_trust_state) == Some(ContactTrustState::Blocked) {
                    return Ok(None);
                }
            }

            // 业务消息级二次幂等防护（防止即使 delivery_id 不同也绝不插两条相同 message_id）
            let dup: i64 = tx.query_row(
                "SELECT COUNT(*) FROM messages WHERE message_id = ?1",
                params![&msg.message_id],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Ok(Some(msg.message_id));
            }

            let sender_name = match conv_kind {
                ConversationKind::Direct => lookup_contact_name(tx, auth_sender_id)
                    .unwrap_or_else(|| short_member_label(auth_sender_id)),
                ConversationKind::Group => group_id_opt
                    .and_then(|gid| lookup_member_or_contact_name(tx, gid, auth_sender_id))
                    .unwrap_or_else(|| short_member_label(auth_sender_id)),
            };

            tx.execute(
                "INSERT INTO messages (
                    message_id, conversation_id, conversation_kind, sender_identity_id,
                    sender_device_id, sender_display_name, is_outgoing, is_system,
                    epoch, body, delivery_state, expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8, 'device_delivered', ?9, ?10, ?11)",
                params![
                    &msg.message_id,
                    conv_id,
                    conv_kind_to_str(conv_kind),
                    &msg.sender_identity_id,
                    &msg.sender_device_id,
                    &sender_name,
                    epoch as i64,
                    &msg.body,
                    msg.sent_at_ms.saturating_add(MAX_ENVELOPE_TTL_MS) as i64,
                    msg.sent_at_ms as i64,
                    now_ms as i64,
                ],
            )?;

            // 未读数 +1（若群已处于 LeavePending，不递增未读提醒）
            let suppress_unread = if let Some(gid) = group_id_opt {
                let st: String = tx.query_row(
                    "SELECT local_member_state FROM groups WHERE group_id = ?1",
                    params![gid],
                    |r| r.get(0),
                )?;
                str_to_member_state(&st) == MemberState::LeavePending
            } else {
                false
            };
            let unread_inc = if suppress_unread { 0i64 } else { 1i64 };
            tx.execute(
                "UPDATE conversations
                 SET current_epoch = ?1,
                     unread_count = unread_count + ?2,
                     last_message_preview = ?3,
                     last_sender_name = ?4,
                     last_activity_ms = MAX(last_activity_ms, ?5)
                 WHERE conversation_id = ?6",
                params![
                    epoch as i64,
                    unread_inc,
                    truncate_preview(&msg.body),
                    &sender_name,
                    msg.sent_at_ms as i64,
                    conv_id,
                ],
            )?;

            // 在同一事务内入队定向端到端“已保存回执”（群回执绝不广播，仅发给原发送设备的 group_receipt 专用路由！）
            enqueue_e2e_delivery_receipt_in_tx(
                tx,
                conv_id,
                conv_kind,
                mls_gid_b64,
                mls_group,
                &me,
                &bundle,
                &msg,
                epoch,
                now_ms,
            )?;

            // 脱敏通知事件（绝不携带消息正文！固定“收到新消息”满足 T07 与隐私规格）
            if !suppress_unread {
                events.push(CoreEvent::MessageReceived {
                    conversation_id: conv_id.to_string(),
                    message_id: msg.message_id.clone(),
                    conversation_kind: conv_kind,
                    sender_display_name: sender_name,
                    notification_title: "OpenChat".into(),
                    notification_body: "收到新消息".into(),
                });
            }
            Ok(Some(msg.message_id))
        }

        InnerBusinessPayload::DeliveryReceipt(receipt) => {
            // 校验回执确系发给本机设备且签名发送者与回执声明接收者一致
            if receipt.target_device_id != me.device_id
                || receipt.receiver_identity_id != auth_sender_id
                || receipt.receiver_device_id != auth_sender_dev
            {
                return Ok(None);
            }

            // 1. 单调更新发送时冻结的 RecipientSnapshot（不增删分母；即使已 ExpiredUnconfirmed 也可迟到升级至 DeviceDelivered！）
            let snap_row: Option<(String, String)> = tx
                .query_row(
                    "SELECT state, conversation_id FROM recipient_snapshots
                     WHERE message_id = ?1 AND device_id = ?2",
                    params![&receipt.message_id, &receipt.receiver_device_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((cur_rep_s, snap_conv_id)) = snap_row else {
                return Ok(None);
            };
            let next_rep = str_to_replica_state(&cur_rep_s)
                .merge_transition(ReplicaDeliveryState::DeviceDelivered);
            tx.execute(
                "UPDATE recipient_snapshots SET state = ?1, updated_at_ms = ?2
                 WHERE message_id = ?3 AND device_id = ?4",
                params![
                    replica_state_to_str(next_rep),
                    now_ms as i64,
                    &receipt.message_id,
                    &receipt.receiver_device_id,
                ],
            )?;

            // 2. 汇总冻结分母送达进度并单调升级消息级状态（绝不降级！）
            let (delivered, total) = count_snapshot_delivery(tx, &receipt.message_id)?;
            let msg_row: Option<(String, String)> = tx
                .query_row(
                    "SELECT delivery_state, conversation_kind FROM messages WHERE message_id = ?1",
                    params![&receipt.message_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((cur_msg_s, msg_kind_s)) = msg_row {
                let msg_kind = str_to_conv_kind(&msg_kind_s);
                let cur_st = str_to_delivery_state(&cur_msg_s);
                let next_st = if total > 0 && delivered == total {
                    cur_st.merge_transition(MessageDeliveryState::DeviceDelivered)
                } else if delivered > 0 && cur_st == MessageDeliveryState::ExpiredUnconfirmed {
                    // 群聊部分迟到回执：保持快照精确计数，全部到达时升至 DeviceDelivered
                    cur_st
                } else {
                    cur_st.merge_transition(MessageDeliveryState::RelayAccepted)
                };
                tx.execute(
                    "UPDATE messages SET delivery_state = ?1, updated_at_ms = ?2
                     WHERE message_id = ?3",
                    params![
                        delivery_state_to_str(next_st),
                        now_ms as i64,
                        &receipt.message_id,
                    ],
                )?;
                let label = format_state_label(msg_kind, next_st, delivered, total);
                events.push(CoreEvent::DeliveryStateChanged {
                    conversation_id: snap_conv_id,
                    message_id: receipt.message_id,
                    delivery_state: next_st,
                    delivery_label: label,
                    delivered_count: delivered,
                    total_recipients: total,
                });
            }
            Ok(None)
        }

        InnerBusinessPayload::GroupInvite(signed_invite) => {
            handle_incoming_group_invite_in_tx(tx, &signed_invite, auth_sender_id, now_ms, events)?;
            Ok(None)
        }

        InnerBusinessPayload::GroupInviteAccept(accept) => {
            handle_incoming_group_invite_accept_in_tx(
                tx,
                &accept,
                auth_sender_id,
                auth_sender_dev,
                now_ms,
            )?;
            Ok(None)
        }

        InnerBusinessPayload::GroupInviteReject(reject) => {
            handle_incoming_group_invite_reject_in_tx(tx, &reject, auth_sender_id, now_ms, events)?;
            Ok(None)
        }

        InnerBusinessPayload::GroupInviteCancel(cancel) => {
            handle_incoming_group_invite_cancel_in_tx(tx, &cancel, auth_sender_id, now_ms, events)?;
            Ok(None)
        }

        InnerBusinessPayload::GroupEpochCommit(commit_meta) => {
            handle_incoming_group_epoch_commit_in_tx(
                tx,
                conv_id,
                &commit_meta,
                now_ms,
                allow_insecure_localhost,
                events,
            )?;
            Ok(None)
        }

        InnerBusinessPayload::GroupLeaveRequest(leave_req) => {
            handle_incoming_group_leave_request_in_tx(
                tx,
                &leave_req,
                auth_sender_id,
                auth_sender_dev,
                now_ms,
            )?;
            Ok(None)
        }

        InnerBusinessPayload::RelayRouteUpdate(route_upd) => {
            handle_incoming_relay_route_update_in_tx(
                tx,
                &route_upd,
                auth_sender_id,
                now_ms,
                allow_insecure_localhost,
            )?;
            Ok(None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn enqueue_e2e_delivery_receipt_in_tx(
    tx: &Connection,
    conv_id: &str,
    conv_kind: ConversationKind,
    mls_gid_b64: &str,
    mls_group: &mut openmls::prelude::MlsGroup,
    me: &crate::client::LocalIdentityRecord,
    bundle: &crate::mls::MlsCredentialBundle,
    msg: &TextMessagePayload,
    epoch: u64,
    now_ms: u64,
) -> CoreResult<()> {
    let receipt = InnerEnvelope::new(InnerBusinessPayload::DeliveryReceipt(E2eDeliveryReceipt {
        conversation_id: conv_id.to_string(),
        message_id: msg.message_id.clone(),
        epoch,
        target_device_id: msg.sender_device_id.clone(),
        receiver_identity_id: me.identity_id.clone(),
        receiver_device_id: me.device_id.clone(),
        persisted_at_ms: now_ms,
    }));
    let receipt_bytes =
        serde_json::to_vec(&receipt).map_err(|e| CoreError::Codec(e.to_string()))?;
    let (mls_ct, _) = encrypt_application_message(tx, mls_group, bundle, &receipt_bytes)?;
    let container = CiphertextContainer::MlsApplication {
        group_id_hint_b64: mls_gid_b64.to_string(),
        mls_message_b64: STANDARD.encode(mls_ct),
    };
    let blob = serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;

    // 关键边界：群回执定向发给原发送设备的 group_receipt 专用路由（绝不广播给其他群成员！）
    let (routes_opt, is_receipt_route) = match conv_kind {
        ConversationKind::Direct => (
            load_peer_routes(tx, &msg.sender_identity_id, &msg.sender_device_id, "direct")?,
            false,
        ),
        ConversationKind::Group => {
            let r = load_peer_routes(
                tx,
                &msg.sender_identity_id,
                &msg.sender_device_id,
                "group_receipt",
            )?;
            (r, true)
        }
    };

    if let Some(routes) = routes_opt {
        enqueue_outbox_for_routes(
            tx,
            None,
            conv_id,
            "mls_application",
            Some(&msg.sender_identity_id),
            &msg.sender_device_id,
            &routes,
            is_receipt_route,
            &blob,
            now_ms.saturating_add(MAX_ENVELOPE_TTL_MS),
            now_ms,
        )?;
    }
    Ok(())
}

fn handle_incoming_group_invite_in_tx(
    tx: &Connection,
    signed: &SignedGroupInvite,
    auth_sender_id: &str,
    now_ms: u64,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    let me = load_local_identity(tx)?;
    if signed.payload.owner_identity_id != auth_sender_id {
        return Ok(());
    }
    // 严格校验发送者为已验证联系人且邀请绑定至本机 identity_id（防 D 转用 C 的邀请！）
    let owner_pub_b64: Option<String> = tx
        .query_row(
            "SELECT identity_pubkey_b64 FROM contacts WHERE identity_id = ?1 AND trust_state = 'verified'",
            params![auth_sender_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(pub_b64) = owner_pub_b64 else {
        return Ok(());
    };
    let owner_vk = decode_ed25519_pubkey(&pub_b64)?;
    if signed
        .verify_for_invitee(&owner_vk.to_bytes(), &me.identity_id, now_ms)
        .is_err()
    {
        return Ok(());
    }

    let owner_name = lookup_contact_name(tx, auth_sender_id);
    let json = serde_json::to_string(signed).map_err(|e| CoreError::Codec(e.to_string()))?;
    tx.execute(
        "INSERT OR IGNORE INTO invites (
            invite_id, kind, group_id, peer_identity_id, peer_device_id,
            peer_display_name, peer_pubkey_b64, payload_json, state,
            created_at_ms, expires_at_ms, updated_at_ms
         ) VALUES (?1, 'group_incoming', ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?8)",
        params![
            &signed.payload.invite_id,
            &signed.payload.group_id,
            &signed.payload.owner_identity_id,
            &signed.payload.owner_device_id,
            owner_name,
            &pub_b64,
            json,
            now_ms as i64,
            signed.payload.expires_at_ms as i64,
        ],
    )?;

    events.push(CoreEvent::InviteUpdated {
        invite_id: signed.payload.invite_id.clone(),
        kind: "group_incoming".into(),
        state: InviteState::Pending,
    });
    Ok(())
}

fn handle_incoming_group_invite_accept_in_tx(
    tx: &Connection,
    accept: &GroupInviteAcceptPayload,
    auth_sender_id: &str,
    auth_sender_dev: &str,
    now_ms: u64,
) -> CoreResult<()> {
    // 严格校验提交接受者就是原受邀者本人（防止 D 伪造或盗用发给 C 的 invite_id！）
    if accept.invitee_identity_id != auth_sender_id || accept.invitee_device_id != auth_sender_dev {
        return Ok(());
    }
    let me = load_local_identity(tx)?;
    let owner_id: Option<String> = tx
        .query_row(
            "SELECT owner_identity_id FROM groups WHERE group_id = ?1",
            params![&accept.group_id],
            |r| r.get(0),
        )
        .optional()?;
    if owner_id.as_deref() != Some(me.identity_id.as_str()) {
        return Ok(());
    }

    // 查发出记录：必须存在、仍为 pending、未过期、且绑定 peer_identity_id == auth_sender_id
    let inv_row: Option<(String, String, String, String, i64)> = tx
        .query_row(
            "SELECT peer_identity_id, peer_display_name, peer_pubkey_b64, state, expires_at_ms
             FROM invites
             WHERE invite_id = ?1 AND group_id = ?2 AND kind = 'group_outgoing'",
            params![&accept.invite_id, &accept.group_id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    r.get(3)?,
                    r.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((expected_peer_id, peer_name, peer_pub_b64, inv_state, inv_exp)) = inv_row else {
        return Ok(());
    };
    if expected_peer_id != auth_sender_id || inv_state != "pending" || now_ms >= inv_exp as u64 {
        return Ok(());
    }

    // 入队群主顺序提交队列（防止并发入群产生分叉 Commit）
    let op_payload = PendingGroupOpPayload::AddMember {
        invite_id: accept.invite_id.clone(),
        invitee_display_name: if peer_name.is_empty() {
            short_member_label(auth_sender_id)
        } else {
            peer_name
        },
        invitee_pubkey_b64: peer_pub_b64,
        key_package_b64: accept.key_package_b64.clone(),
        group_relay_routes: accept.group_relay_routes.clone(),
        receipt_relay_routes: accept.receipt_relay_routes.clone(),
    };
    let json = serde_json::to_string(&op_payload).map_err(|e| CoreError::Codec(e.to_string()))?;
    tx.execute(
        "INSERT INTO pending_group_ops (
            group_id, op_kind, target_identity_id, target_device_id,
            payload_json, state, created_at_ms
         ) VALUES (?1, 'add_member', ?2, ?3, ?4, 'queued', ?5)",
        params![
            &accept.group_id,
            auth_sender_id,
            auth_sender_dev,
            json,
            now_ms as i64,
        ],
    )?;
    Ok(())
}

fn handle_incoming_group_invite_reject_in_tx(
    tx: &Connection,
    reject: &GroupInviteRejectPayload,
    auth_sender_id: &str,
    now_ms: u64,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    if reject.invitee_identity_id != auth_sender_id {
        return Ok(());
    }
    let affected = tx.execute(
        "UPDATE invites SET state = 'rejected', updated_at_ms = ?1
         WHERE invite_id = ?2 AND group_id = ?3 AND kind = 'group_outgoing'
           AND peer_identity_id = ?4 AND state = 'pending'",
        params![
            now_ms as i64,
            &reject.invite_id,
            &reject.group_id,
            auth_sender_id
        ],
    )?;
    if affected > 0 {
        events.push(CoreEvent::InviteUpdated {
            invite_id: reject.invite_id.clone(),
            kind: "group_outgoing".into(),
            state: InviteState::Rejected,
        });
    }
    Ok(())
}

fn handle_incoming_group_invite_cancel_in_tx(
    tx: &Connection,
    cancel: &GroupInviteCancelPayload,
    auth_sender_id: &str,
    now_ms: u64,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    if cancel.owner_identity_id != auth_sender_id {
        return Ok(());
    }
    let affected = tx.execute(
        "UPDATE invites SET state = 'cancelled', updated_at_ms = ?1
         WHERE invite_id = ?2 AND group_id = ?3 AND kind = 'group_incoming'
           AND peer_identity_id = ?4 AND state = 'pending'",
        params![
            now_ms as i64,
            &cancel.invite_id,
            &cancel.group_id,
            auth_sender_id
        ],
    )?;
    if affected > 0 {
        events.push(CoreEvent::InviteUpdated {
            invite_id: cancel.invite_id.clone(),
            kind: "group_incoming".into(),
            state: InviteState::Cancelled,
        });
    }
    Ok(())
}

fn handle_incoming_group_epoch_commit_in_tx(
    tx: &Connection,
    conv_id: &str,
    meta: &GroupEpochCommitPayload,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    let me = load_local_identity(tx)?;

    // 验证并更新随附的成员签名群路由与群回执路由（严格防回滚，绝不自动把群成员加为联系人！）
    let mut seen_group_owner: HashSet<(String, String)> = HashSet::new();
    for signed_route in &meta.member_routes {
        let Ok(vk) = decode_ed25519_pubkey(&signed_route.payload.owner_identity_pubkey_b64) else {
            continue;
        };
        let pub_bytes = vk.to_bytes();
        let fp = derive_identity_fingerprint(&pub_bytes);
        let owner_id = format!("id_{}", &fp[..24]);
        if owner_id == me.identity_id {
            continue;
        }

        // 区分 group 路由与 group_receipt 专用路由
        let is_receipt = signed_route
            .payload
            .relays
            .first()
            .is_some_and(|r| token_is_group_receipt_grant(&r.write_token))
            || !seen_group_owner.insert((
                owner_id.clone(),
                signed_route.payload.owner_device_id.clone(),
            ));
        let route_kind = if is_receipt { "group_receipt" } else { "group" };

        // 允许同版本幂等，严格拒绝旧版本回滚与伪造签名
        let _ = verify_and_store_peer_routes(
            tx,
            &owner_id,
            &pub_bytes,
            route_kind,
            signed_route,
            now_ms,
            allow_insecure_localhost,
        );
    }

    // 记录 EpochCommit 审计并写入明确的系统事件条
    let change_str = match meta.change_kind {
        GroupChangeKind::MemberAdded => "member_added",
        GroupChangeKind::MemberRemoved => "member_removed",
        GroupChangeKind::MemberLeft => "member_left",
        GroupChangeKind::KeyUpdate => "key_update",
    };
    tx.execute(
        "INSERT OR IGNORE INTO epoch_commits (
            group_id, new_epoch, commit_id, previous_epoch,
            change_kind, affected_identity_id, committed_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            &meta.group_id,
            meta.new_epoch as i64,
            &meta.commit_id,
            meta.previous_epoch as i64,
            change_str,
            &meta.affected_identity_id,
            meta.committed_at_ms as i64,
        ],
    )?;

    if let Some(aff_id) = &meta.affected_identity_id {
        let aff_name = lookup_member_or_contact_name(tx, &meta.group_id, aff_id)
            .unwrap_or_else(|| short_member_label(aff_id));
        let summary = match meta.change_kind {
            GroupChangeKind::MemberAdded => format!("{aff_name} 加入了群聊"),
            GroupChangeKind::MemberRemoved => format!("{aff_name} 已被移出群聊"),
            GroupChangeKind::MemberLeft => format!("{aff_name} 已退出群聊"),
            GroupChangeKind::KeyUpdate => "群密钥已轮换更新".into(),
        };
        if meta.change_kind == GroupChangeKind::MemberLeft {
            tx.execute(
                "UPDATE group_members SET state = 'left', updated_at_ms = ?1
                 WHERE group_id = ?2 AND identity_id = ?3",
                params![now_ms as i64, &meta.group_id, aff_id],
            )?;
        }
        let _ = insert_system_event_message(
            tx,
            conv_id,
            ConversationKind::Group,
            meta.new_epoch,
            &summary,
            now_ms,
        )?;
        events.push(CoreEvent::GroupMembershipChanged {
            group_id: meta.group_id.clone(),
            conversation_id: conv_id.to_string(),
            new_epoch: meta.new_epoch,
            summary,
        });
    }
    Ok(())
}

fn handle_incoming_group_leave_request_in_tx(
    tx: &Connection,
    leave: &GroupLeaveRequestPayload,
    auth_sender_id: &str,
    auth_sender_dev: &str,
    now_ms: u64,
) -> CoreResult<()> {
    if leave.requester_identity_id != auth_sender_id || leave.requester_device_id != auth_sender_dev
    {
        return Ok(());
    }
    let me = load_local_identity(tx)?;
    let owner_id: Option<String> = tx
        .query_row(
            "SELECT owner_identity_id FROM groups WHERE group_id = ?1",
            params![&leave.group_id],
            |r| r.get(0),
        )
        .optional()?;
    // 只有群主处理退群请求，且群主不能处理自己的退群请求
    if owner_id.as_deref() != Some(me.identity_id.as_str()) || auth_sender_id == me.identity_id {
        return Ok(());
    }

    let member_row: Option<(String, String)> = tx
        .query_row(
            "SELECT display_name, state FROM group_members
             WHERE group_id = ?1 AND identity_id = ?2",
            params![&leave.group_id, auth_sender_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((name, st_str)) = member_row else {
        return Ok(());
    };
    if !matches!(
        str_to_member_state(&st_str),
        MemberState::Active | MemberState::LeavePending
    ) {
        return Ok(());
    }

    let op_payload = PendingGroupOpPayload::RemoveMember {
        target_display_name: name,
        is_self_leave: true,
    };
    let json = serde_json::to_string(&op_payload).map_err(|e| CoreError::Codec(e.to_string()))?;
    tx.execute(
        "INSERT INTO pending_group_ops (
            group_id, op_kind, target_identity_id, target_device_id,
            payload_json, state, created_at_ms
         ) VALUES (?1, 'member_leave', ?2, ?3, ?4, 'queued', ?5)",
        params![
            &leave.group_id,
            auth_sender_id,
            auth_sender_dev,
            json,
            now_ms as i64,
        ],
    )?;
    Ok(())
}

fn handle_incoming_relay_route_update_in_tx(
    tx: &Connection,
    upd: &RelayRouteUpdatePayload,
    auth_sender_id: &str,
    now_ms: u64,
    allow_insecure_localhost: bool,
) -> CoreResult<()> {
    // 从已验证联系人或群成员获取受信任公钥（严禁盲信报文内自带公钥）
    let pub_b64: Option<String> = match &upd.scope {
        RouteUpdateScope::DirectConversation { .. } => tx
            .query_row(
                "SELECT identity_pubkey_b64 FROM contacts WHERE identity_id = ?1",
                params![auth_sender_id],
                |r| r.get(0),
            )
            .optional()?,
        RouteUpdateScope::GroupConversation { group_id } => tx
            .query_row(
                "SELECT identity_pubkey_b64 FROM group_members
                 WHERE group_id = ?1 AND identity_id = ?2",
                params![group_id, auth_sender_id],
                |r| r.get(0),
            )
            .optional()?,
    };
    let Some(pub_b64) = pub_b64 else {
        return Ok(());
    };
    let expected_vk = decode_ed25519_pubkey(&pub_b64)?;
    let expected_bytes = expected_vk.to_bytes();

    let primary_kind = match upd.scope {
        RouteUpdateScope::DirectConversation { .. } => "direct",
        RouteUpdateScope::GroupConversation { .. } => "group",
    };

    // 严格验签 + 单调递增版本防回滚（旧版本直接拒收并保留当前有效缓存）
    let _ = verify_and_store_peer_routes(
        tx,
        auth_sender_id,
        &expected_bytes,
        primary_kind,
        &upd.signed_routes,
        now_ms,
        allow_insecure_localhost,
    );
    if let Some(rr) = &upd.receipt_routes {
        let _ = verify_and_store_peer_routes(
            tx,
            auth_sender_id,
            &expected_bytes,
            "group_receipt",
            rr,
            now_ms,
            allow_insecure_localhost,
        );
    }
    Ok(())
}

// =========================================================================
// 未来 Epoch 乱序缓冲与冲刷（支持 T11 乱序收件收敛）
// =========================================================================

#[allow(clippy::too_many_arguments)]
fn buffer_future_epoch_item(
    tx: &Connection,
    group_id: &str,
    target_epoch: u64,
    frame_kind: &str,
    delivery_id: &str,
    container: &CiphertextContainer,
    now_ms: u64,
    expires_at_ms: u64,
) -> CoreResult<()> {
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM future_epoch_buffer WHERE group_id = ?1",
        params![group_id],
        |r| r.get(0),
    )?;
    if count >= MAX_FUTURE_BUFFER_PER_GROUP {
        return Ok(());
    }
    let json = serde_json::to_string(container).map_err(|e| CoreError::Codec(e.to_string()))?;
    tx.execute(
        "INSERT INTO future_epoch_buffer (
            group_id, target_epoch, frame_kind, delivery_id, container_json,
            received_at_ms, expires_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            group_id,
            target_epoch as i64,
            frame_kind,
            delivery_id,
            json,
            now_ms as i64,
            expires_at_ms as i64,
        ],
    )?;
    Ok(())
}

fn drain_future_epoch_buffer_in_tx(
    tx: &Connection,
    group_id: &str,
    now_ms: u64,
    allow_insecure_localhost: bool,
    events: &mut Vec<CoreEvent>,
) -> CoreResult<()> {
    loop {
        let cur_epoch: Option<i64> = tx
            .query_row(
                "SELECT current_epoch FROM groups WHERE group_id = ?1",
                params![group_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(cur_epoch) = cur_epoch else {
            break;
        };

        // 先取出当前 epoch 对应的缓冲应用消息与 Commit（先应用同 Epoch 消息，再合并 Commit 推进到下一 Epoch！）
        let next_item: Option<(i64, String, String, String, i64)> = tx
            .query_row(
                "SELECT buf_id, frame_kind, delivery_id, container_json, expires_at_ms
                 FROM future_epoch_buffer
                 WHERE group_id = ?1 AND target_epoch = ?2
                 ORDER BY CASE WHEN frame_kind = 'mls_application' THEN 0 ELSE 1 END, buf_id ASC
                 LIMIT 1",
                params![group_id, cur_epoch],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;

        let Some((buf_id, _frame_kind, delivery_id, container_json, exp_ms)) = next_item else {
            break;
        };
        tx.execute(
            "DELETE FROM future_epoch_buffer WHERE buf_id = ?1",
            params![buf_id],
        )?;

        let container: CiphertextContainer =
            serde_json::from_str(&container_json).map_err(|e| CoreError::Codec(e.to_string()))?;
        match container {
            CiphertextContainer::MlsApplication {
                group_id_hint_b64,
                mls_message_b64,
            } => {
                let _ = handle_mls_application_in_tx(
                    tx,
                    &group_id_hint_b64,
                    &mls_message_b64,
                    &delivery_id,
                    exp_ms as u64,
                    now_ms,
                    allow_insecure_localhost,
                    events,
                )?;
            }
            CiphertextContainer::MlsCommit {
                group_id_hint_b64,
                epoch,
                mls_commit_b64,
            } => {
                let _ = handle_mls_commit_in_tx(
                    tx,
                    &group_id_hint_b64,
                    epoch,
                    &mls_commit_b64,
                    &delivery_id,
                    exp_ms as u64,
                    now_ms,
                    allow_insecure_localhost,
                    events,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

// =========================================================================
// 内部辅助函数
// =========================================================================

/// 返回本地已验证群记录中绑定的群主 MLS 身份（账号 + 设备）。
///
/// 仅存在 `groups.owner_*` 还不够：对应的 owner 叶子必须仍在本地成员表中，
/// 且设备绑定一致。这样所有入站 staged Commit 都能在合并前使用同一份可信 guard。
fn verified_group_owner_mls_identity(
    tx: &Connection,
    group_id: &str,
) -> CoreResult<Option<Vec<u8>>> {
    let owner: Option<(String, String)> = tx
        .query_row(
            "SELECT g.owner_identity_id, g.owner_device_id
             FROM groups g
             JOIN group_members gm
               ON gm.group_id = g.group_id
              AND gm.identity_id = g.owner_identity_id
              AND gm.device_id = g.owner_device_id
              AND gm.role = 'owner'
              AND gm.state IN ('active', 'leave_pending')
             WHERE g.group_id = ?1",
            params![group_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(owner.map(|(identity_id, device_id)| format!("{identity_id}:{device_id}").into_bytes()))
}

fn count_snapshot_delivery(tx: &Connection, message_id: &str) -> CoreResult<(usize, usize)> {
    let total: i64 = tx.query_row(
        "SELECT COUNT(*) FROM recipient_snapshots WHERE message_id = ?1",
        params![message_id],
        |r| r.get(0),
    )?;
    let delivered: i64 = tx.query_row(
        "SELECT COUNT(*) FROM recipient_snapshots WHERE message_id = ?1 AND state = 'device_delivered'",
        params![message_id],
        |r| r.get(0),
    )?;
    Ok((delivered as usize, total as usize))
}

fn format_state_label(
    kind: ConversationKind,
    state: MessageDeliveryState,
    delivered: usize,
    total: usize,
) -> String {
    match kind {
        ConversationKind::Direct => state.direct_display_label().to_string(),
        ConversationKind::Group => {
            if total > 0 && delivered > 0 {
                format!("{delivered}/{total} 台成员设备已收到")
            } else if state == MessageDeliveryState::RelayAccepted && total > 0 {
                format!("已寄存 · 0/{total} 台成员设备已收到")
            } else {
                state.direct_display_label().to_string()
            }
        }
    }
}

fn lookup_group_id_by_conv(tx: &Connection, conv_id: Option<&str>) -> CoreResult<Option<String>> {
    let Some(cid) = conv_id else {
        return Ok(None);
    };
    tx.query_row(
        "SELECT group_id FROM conversations WHERE conversation_id = ?1",
        params![cid],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .map(|o| o.flatten())
    .map_err(CoreError::Db)
}

fn lookup_contact_name(tx: &Connection, identity_id: &str) -> Option<String> {
    tx.query_row(
        "SELECT display_name FROM contacts WHERE identity_id = ?1",
        params![identity_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn lookup_member_or_contact_name(
    tx: &Connection,
    group_id: &str,
    identity_id: &str,
) -> Option<String> {
    tx.query_row(
        "SELECT display_name FROM group_members WHERE group_id = ?1 AND identity_id = ?2",
        params![group_id, identity_id],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .or_else(|| lookup_contact_name(tx, identity_id))
}

fn short_member_label(identity_id: &str) -> String {
    let tail: String = identity_id
        .chars()
        .rev()
        .take(6)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("成员_{tail}")
}

/// 纯结构检测 `wycap1.<payload>.<sig>` 令牌是否属于 `WriteGrantKind::GroupReceipt`。
fn token_is_group_receipt_grant(token: &str) -> bool {
    let mut parts = token.split('.');
    let Some(prefix) = parts.next() else {
        return false;
    };
    let Some(payload_b64) = parts.next() else {
        return false;
    };
    if prefix != weiyi_protocol::CAPABILITY_TOKEN_PREFIX {
        return false;
    }
    let Ok(bytes) = URL_SAFE_NO_PAD.decode(payload_b64) else {
        return false;
    };
    let Ok(claims) = serde_json::from_slice::<CapabilityClaims>(&bytes) else {
        return false;
    };
    matches!(
        claims.scope,
        CapabilityScope::Write {
            grant: WriteGrantKind::GroupReceipt { .. }
        }
    )
}
