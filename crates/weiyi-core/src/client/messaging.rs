//! 单聊与群聊消息收发（单 SQLCipher 事务加密/快照冻结/Outbox）、分页查询、草稿隔离与本地搜索。
//!
//! 关键工程不变量：
//! - 发送原子性：`Message` 写入 + OpenMLS 一次组加密 + 新 MLS 状态落盘 + 冻结 `RecipientSnapshot`
//!   （自动排除发送者）+ `Outbox` 固定 7 天副本入队，严格在**同一个 SQLCipher 事务**内提交；
//! - 重启后仅重投 `Outbox` 中的既有密文，绝不重复推进 MLS 状态；
//! - 严禁实现任何“为所有人撤回”或“已读回执”；
//! - 搜索只在本地 SQLCipher 内执行，绝不向驿站发起搜索请求。

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use weiyi_protocol::{
    CiphertextContainer, ContactTrustState, ConversationKind, InnerBusinessPayload, InnerEnvelope,
    MemberState, MessageDeliveryState, RecipientSnapshot, TextMessagePayload, MAX_ENVELOPE_TTL_MS,
    MAX_TEXT_MESSAGE_BYTES,
};

use crate::client::{
    conv_kind_to_str, delivery_state_to_str, enqueue_outbox_for_routes,
    enqueue_route_pending_outbox, load_active_group_members,
    load_local_identity, load_mls_bundle, load_peer_routes, new_opaque_id, replica_state_to_str,
    str_to_conv_kind, str_to_delivery_state, str_to_member_state, str_to_replica_state,
    str_to_trust_state, truncate_preview, WeiYiClient,
};
use crate::error::{CoreError, CoreResult};
use crate::mls::{encrypt_application_message, load_mls_group};
use crate::models::{
    ConversationSummary, FrozenRecipientDetail, MessageDeliveryDetail, MessagePage, MessageView,
    RelayReplicaDetail,
};
use crate::storage::Failpoint;

impl WeiYiClient {
    /// 发送单聊或群聊纯文本/emoji/多行消息（崩溃安全单事务：加密一次 + 冻结快照 + 写入 Outbox）。
    ///
    /// 若群聊存在未确认的成员变动且 `confirm_membership_change == false`，返回
    /// `CoreError::GroupMembershipChanged` 以驱动界面弹窗确认“群成员已变化，请确认发送”。
    pub fn send_text_message(
        &mut self,
        conversation_id: &str,
        body: &str,
        confirm_membership_change: bool,
    ) -> CoreResult<MessageView> {
        if body.is_empty() {
            return Err(CoreError::InvalidState("消息正文不能为空".into()));
        }
        if body.len() > MAX_TEXT_MESSAGE_BYTES {
            return Err(CoreError::InvalidState(format!(
                "单条文本消息超出上限（{} 字节）",
                MAX_TEXT_MESSAGE_BYTES
            )));
        }

        // 模拟本地空间不足故障点：不推进 MLS、不落库、不入 Outbox，返回明确中文错误。
        if self.failpoint == Failpoint::SimulateStorageFull {
            return Err(CoreError::StorageFull(
                "空间不足，尚未保存（模拟磁盘满故障点）".into(),
            ));
        }

        let now_ms = self.now_ms();
        let expires_at_ms = now_ms.saturating_add(MAX_ENVELOPE_TTL_MS);
        let message_id = new_opaque_id("msg");

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let conv_row: Option<(
            String,
            Option<String>,
            Option<String>,
            String,
            i64,
            i64,
            i64,
        )> = tx
            .query_row(
                "SELECT kind, peer_identity_id, group_id, mls_group_id_b64, current_epoch,
                        membership_change_unconfirmed, needs_reinvite
                 FROM conversations WHERE conversation_id = ?1",
                params![conversation_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()?;
        let (
            kind_str,
            peer_identity_id,
            group_id,
            mls_gid_b64,
            _current_epoch,
            membership_unconfirmed,
            needs_reinvite,
        ) = conv_row
            .ok_or_else(|| CoreError::NotFound(format!("会话不存在: {conversation_id}")))?;
        let conv_kind = str_to_conv_kind(&kind_str);

        // 离线时不能假设本地群成员表仍是最新名册。安全地保留可恢复草稿，
        // 等用户在线并完成最新 Epoch/成员变更同步后再显式发送。
        if conv_kind == ConversationKind::Group && (self.offline || self.group_send_sync_barrier) {
            tx.execute(
                "INSERT INTO drafts (conversation_id, body, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(conversation_id) DO UPDATE SET
                    body = excluded.body,
                    updated_at_ms = excluded.updated_at_ms",
                params![conversation_id, body, now_ms as i64],
            )?;
            tx.commit()?;
            return Err(CoreError::InvalidState(
                "当前群会话尚未完成在线同步，已阻止外投并保留草稿；同步后请重新确认发送".into(),
            ));
        }

        if needs_reinvite != 0 {
            return Err(CoreError::InvalidState(
                "群会话状态已跨 7 天脱节，需群主重新邀请后才能发送消息（绝不降级明文）".into(),
            ));
        }

        // 收集目标设备列表（严格排除发送者自身）并执行信任/成员状态前置门禁
        // 群消息的收件设备集合与路由集合分开处理：没有当前签名路由的成员仍然
        // 必须进入冻结快照分母，不能因为路由暂缺而静默消失。
        let mut target_devices: Vec<(
            String,
            String,
            Option<weiyi_protocol::SignedRelayRouteList>,
        )> = Vec::new();

        match conv_kind {
            ConversationKind::Direct => {
                let peer_id = peer_identity_id.ok_or_else(|| {
                    CoreError::InvalidState("单聊会话缺少 peer_identity_id".into())
                })?;
                let contact_row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT device_id, display_name, trust_state FROM contacts WHERE identity_id = ?1",
                        params![&peer_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let (peer_dev, peer_name, trust_str) = contact_row
                    .ok_or_else(|| CoreError::NotFound(format!("联系人不存在: {peer_id}")))?;
                match str_to_trust_state(&trust_str) {
                    ContactTrustState::Blocked => {
                        return Err(CoreError::ContactBlocked(peer_name));
                    }
                    ContactTrustState::IdentityChanged => {
                        return Err(CoreError::IdentityChanged(format!(
                            "联系人 {peer_name} 安全指纹已变化，请重新核验后再发送"
                        )));
                    }
                    ContactTrustState::Verified => {}
                }
                let routes =
                    load_peer_routes(&tx, &peer_id, &peer_dev, "direct")?.ok_or_else(|| {
                        CoreError::InvalidState(format!(
                            "缺少联系人 {peer_name} 的签名收件节点路由"
                        ))
                    })?;
                target_devices.push((peer_id, peer_dev, Some(routes)));
            }
            ConversationKind::Group => {
                let gid = group_id
                    .as_deref()
                    .ok_or_else(|| CoreError::InvalidState("群会话缺少 group_id".into()))?;
                let local_state_str: String = tx.query_row(
                    "SELECT local_member_state FROM groups WHERE group_id = ?1",
                    params![gid],
                    |r| r.get(0),
                )?;
                match str_to_member_state(&local_state_str) {
                    MemberState::Active => {}
                    MemberState::LeavePending => {
                        return Err(CoreError::PermissionDenied(
                            "已发起退群（退群待生效），本机已立即禁止发送新消息".into(),
                        ));
                    }
                    MemberState::Left | MemberState::Removed => {
                        return Err(CoreError::PermissionDenied(
                            "您已退出或被移出该群，仅可浏览本地历史，无法发送消息".into(),
                        ));
                    }
                }
                if membership_unconfirmed != 0 && !confirm_membership_change {
                    return Err(CoreError::GroupMembershipChanged(
                        "群成员已变化，请确认发送".into(),
                    ));
                }
                if confirm_membership_change && membership_unconfirmed != 0 {
                    tx.execute(
                        "UPDATE conversations SET membership_change_unconfirmed = 0 WHERE conversation_id = ?1",
                        params![conversation_id],
                    )?;
                }

                let active_members = load_active_group_members(&tx, gid)?;
                for (mem_id, mem_dev) in active_members {
                    if mem_dev == me.device_id {
                        continue;
                    }
                    let routes = load_peer_routes(&tx, &mem_id, &mem_dev, "group")?;
                    target_devices.push((mem_id, mem_dev, routes));
                }
            }
        }

        // 1. 加载 OpenMLS 组并在此唯一事务内执行一次组加密（推进本地 MLS 发送棘轮一次）
        let mls_gid_bytes = STANDARD
            .decode(&mls_gid_b64)
            .map_err(|e| CoreError::Codec(e.to_string()))?;
        let mut mls_group = load_mls_group(&tx, &mls_gid_bytes)?;
        let current_epoch = mls_group.epoch().as_u64();

        let payload = TextMessagePayload {
            conversation_id: conversation_id.to_string(),
            conversation_kind: conv_kind,
            message_id: message_id.clone(),
            sender_identity_id: me.identity_id.clone(),
            sender_device_id: me.device_id.clone(),
            epoch: current_epoch,
            sent_at_ms: now_ms,
            body: body.to_string(),
        };
        payload.validate()?;

        let inner = InnerEnvelope::new(InnerBusinessPayload::TextMessage(payload));
        let inner_bytes =
            serde_json::to_vec(&inner).map_err(|e| CoreError::Codec(e.to_string()))?;
        let (mls_ct, used_epoch) =
            encrypt_application_message(&tx, &mut mls_group, &bundle, &inner_bytes)?;
        let container = CiphertextContainer::MlsApplication {
            group_id_hint_b64: mls_gid_b64,
            mls_message_b64: STANDARD.encode(mls_ct),
        };
        let ciphertext_blob =
            serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;

        // 2. 冻结发送时 RecipientSnapshot（强制排除发送者自身设备，后续成员变更绝不改写此快照）
        let snapshot = RecipientSnapshot::freeze(
            &message_id,
            conversation_id,
            used_epoch,
            now_ms,
            &me.device_id,
            target_devices
                .iter()
                .map(|(id, dev, _)| (id.clone(), dev.clone())),
        );
        for entry in &snapshot.entries {
            tx.execute(
                "INSERT INTO recipient_snapshots (
                    message_id, device_id, conversation_id, identity_id,
                    epoch, state, frozen_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    &snapshot.message_id,
                    &entry.device_id,
                    &snapshot.conversation_id,
                    &entry.identity_id,
                    snapshot.epoch as i64,
                    replica_state_to_str(entry.state),
                    now_ms as i64,
                ],
            )?;
        }

        // 3. 落库业务 Message（初始状态 Pending = "待发送"，固定 7 天 expires_at_ms）
        tx.execute(
            "INSERT INTO messages (
                message_id, conversation_id, conversation_kind, sender_identity_id,
                sender_device_id, sender_display_name, is_outgoing, is_system,
                epoch, body, delivery_state, expires_at_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 0, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                &message_id,
                conversation_id,
                conv_kind_to_str(conv_kind),
                &me.identity_id,
                &me.device_id,
                &me.display_name,
                used_epoch as i64,
                body,
                delivery_state_to_str(MessageDeliveryState::Pending),
                expires_at_ms as i64,
                now_ms as i64,
            ],
        )?;

        // 4. 更新会话摘要并清空对应会话草稿
        tx.execute(
            "UPDATE conversations
             SET current_epoch = ?1, last_message_preview = ?2,
                 last_sender_name = ?3, last_activity_ms = MAX(last_activity_ms, ?4)
             WHERE conversation_id = ?5",
            params![
                used_epoch as i64,
                truncate_preview(body),
                &me.display_name,
                now_ms as i64,
                conversation_id,
            ],
        )?;
        tx.execute(
            "DELETE FROM drafts WHERE conversation_id = ?1",
            params![conversation_id],
        )?;

        // 5. 按冻结目标设备的签名路由扇出至 Outbox（同一目标设备的多站副本共享同一 delivery_id 与同一密文）
        for (target_id, target_dev, routes) in &target_devices {
            match routes {
                Some(routes) => {
                    enqueue_outbox_for_routes(
                        &tx,
                        Some(&message_id),
                        conversation_id,
                        "mls_application",
                        Some(target_id),
                        target_dev,
                        routes,
                        false,
                        &ciphertext_blob,
                        expires_at_ms,
                        now_ms,
                    )?;
                }
                None => {
                    enqueue_route_pending_outbox(
                        &tx,
                        Some(&message_id),
                        conversation_id,
                        "mls_application",
                        Some(target_id),
                        target_dev,
                        false,
                        &ciphertext_blob,
                        expires_at_ms,
                        now_ms,
                    )?;
                }
            }
        }

        // 6. 同库原子提交：OpenMLS 棘轮状态 + Message + RecipientSnapshot + Outbox 一起落盘！
        tx.commit().map_err(|e| {
            let core_err = CoreError::Db(e);
            if core_err.is_storage_full() {
                CoreError::StorageFull("空间不足，尚未保存".into())
            } else {
                core_err
            }
        })?;

        // 测试崩溃点：加密与 Outbox 持久化已提交，但尚未发往任何驿站时中止进程（T02-c）。
        if self.failpoint == Failpoint::AfterEncryptBeforeSend {
            return Err(CoreError::FailpointTriggered(
                "after_encrypt_before_send".into(),
            ));
        }

        self.get_message_view(&message_id)?
            .ok_or_else(|| CoreError::NotFound(message_id))
    }

    /// 在尚未开始外投前取消一条处于“待发送”状态的本地消息。
    pub fn cancel_pending_message(&mut self, message_id: &str) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state_str, is_outgoing): (String, i64) = tx
            .query_row(
                "SELECT delivery_state, is_outgoing FROM messages WHERE message_id = ?1 AND deleted_locally = 0",
                params![message_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| CoreError::NotFound(format!("消息不存在: {message_id}")))?;
        if is_outgoing == 0 || str_to_delivery_state(&state_str) != MessageDeliveryState::Pending {
            return Err(CoreError::InvalidState(
                "仅可取消尚未外投的“待发送”消息".into(),
            ));
        }
        let attempted: i64 = tx.query_row(
            "SELECT COUNT(*) FROM outbox WHERE message_id = ?1 AND (attempts > 0 OR status = 'accepted')",
            params![message_id],
            |r| r.get(0),
        )?;
        if attempted > 0 {
            return Err(CoreError::InvalidState(
                "消息已开始向驿站外投，不可取消".into(),
            ));
        }
        tx.execute(
            "UPDATE outbox SET status = 'cancelled', updated_at_ms = ?1 WHERE message_id = ?2",
            params![now_ms as i64, message_id],
        )?;
        tx.execute(
            "UPDATE messages SET deleted_locally = 1, body = '', updated_at_ms = ?1 WHERE message_id = ?2",
            params![now_ms as i64, message_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 手动确认重新发送一条超过 7 天仍“未确认送达”的消息（严格创建新 message_id 与新 7 天期限，不续期旧信）。
    pub fn resend_expired_message(&mut self, message_id: &str) -> CoreResult<MessageView> {
        let row: Option<(String, String, String)> = self
            .db
            .conn()
            .query_row(
                "SELECT conversation_id, body, delivery_state
                 FROM messages
                 WHERE message_id = ?1 AND is_outgoing = 1 AND deleted_locally = 0",
                params![message_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (conv_id, body, state_str) =
            row.ok_or_else(|| CoreError::NotFound(format!("消息不存在: {message_id}")))?;
        let state = str_to_delivery_state(&state_str);
        if state != MessageDeliveryState::ExpiredUnconfirmed
            && state != MessageDeliveryState::RetryableFailure
        {
            return Err(CoreError::InvalidState(
                "仅“未确认送达”或“暂未寄存”的消息需要手动重发为新消息".into(),
            ));
        }
        self.send_text_message(&conv_id, &body, true)
    }

    /// 删除本机单条消息记录（仅删除本机加密库内正文，绝非“为所有人撤回”）。
    pub fn delete_local_message(&mut self, message_id: &str) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let affected = self.db.conn().execute(
            "UPDATE messages
             SET deleted_locally = 1, body = '', updated_at_ms = ?1
             WHERE message_id = ?2 AND deleted_locally = 0",
            params![now_ms as i64, message_id],
        )?;
        if affected == 0 {
            return Err(CoreError::NotFound(format!("消息不存在: {message_id}")));
        }
        Ok(())
    }

    /// 仅清零本机未读计数（严禁产生或发送任何“已读回执”）。
    pub fn mark_conversation_read(&mut self, conversation_id: &str) -> CoreResult<()> {
        self.db.conn().execute(
            "UPDATE conversations SET unread_count = 0 WHERE conversation_id = ?1",
            params![conversation_id],
        )?;
        Ok(())
    }

    /// 保存指定会话的独立草稿（单聊与群聊按 `conversation_id` 严格隔离）。
    pub fn save_draft(&mut self, conversation_id: &str, body: &str) -> CoreResult<()> {
        let exists: i64 = self.db.conn().query_row(
            "SELECT COUNT(*) FROM conversations WHERE conversation_id = ?1",
            params![conversation_id],
            |r| r.get(0),
        )?;
        if exists == 0 {
            return Err(CoreError::NotFound(format!(
                "会话不存在: {conversation_id}"
            )));
        }
        let now_ms = self.now_ms();
        if body.is_empty() {
            self.db.conn().execute(
                "DELETE FROM drafts WHERE conversation_id = ?1",
                params![conversation_id],
            )?;
        } else {
            self.db.conn().execute(
                "INSERT INTO drafts (conversation_id, body, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(conversation_id) DO UPDATE SET
                    body = excluded.body,
                    updated_at_ms = excluded.updated_at_ms",
                params![conversation_id, body, now_ms as i64],
            )?;
        }
        Ok(())
    }

    /// 读取指定会话的独立草稿。
    pub fn get_draft(&self, conversation_id: &str) -> CoreResult<String> {
        let body: Option<String> = self
            .db
            .conn()
            .query_row(
                "SELECT body FROM drafts WHERE conversation_id = ?1",
                params![conversation_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(body.unwrap_or_default())
    }

    /// 列出混排的单聊与群聊会话列表（按最新活动时间倒序，支持分页）。
    pub fn list_conversations(
        &self,
        limit: usize,
        offset: usize,
    ) -> CoreResult<Vec<ConversationSummary>> {
        self.query_conversations(limit,offset,None)
    }

    pub fn get_conversation(&self, id: &str) -> CoreResult<Option<ConversationSummary>> {
        Ok(self.query_conversations(1, 0, Some(id))?.into_iter().next())
    }

    fn query_conversations(&self, limit:usize, offset:usize, id:Option<&str>) -> CoreResult<Vec<ConversationSummary>> {
        let limit = limit.clamp(1, 500) as i64;
        let offset = offset as i64;
        let filter = if id.is_some() { "c.conversation_id = ?3" } else { "?3 IS NULL" };
        let mut stmt = self.db.conn().prepare(&format!(
            "SELECT c.conversation_id, c.kind, c.title, c.peer_identity_id, c.group_id,
                    c.current_epoch, c.unread_count, c.last_message_preview, c.last_sender_name,
                    c.last_activity_ms, d.body, g.local_member_state,
                    c.membership_change_unconfirmed, c.needs_reinvite,
                    (SELECT COUNT(*) FROM group_members gm
                     WHERE gm.group_id = c.group_id AND gm.state IN ('active', 'leave_pending'))
             FROM conversations c
             LEFT JOIN drafts d ON d.conversation_id = c.conversation_id
             LEFT JOIN groups g ON g.group_id = c.group_id
             WHERE {filter}
             ORDER BY c.last_activity_ms DESC, c.created_at_ms DESC, c.conversation_id
             LIMIT ?1 OFFSET ?2",
        ))?;
        let rows = stmt.query_map(params![limit, offset, id], |r| {
            let kind = str_to_conv_kind(&r.get::<_, String>(1)?);
            let group_id: Option<String> = r.get(4)?;
            let local_state_opt: Option<String> = r.get(11)?;
            let active_cnt: i64 = r.get(14)?;
            Ok(ConversationSummary {
                conversation_id: r.get(0)?,
                kind,
                title: r.get(2)?,
                peer_identity_id: r.get(3)?,
                active_member_count: group_id.as_ref().map(|_| active_cnt as usize),
                group_id,
                current_epoch: r.get::<_, i64>(5)? as u64,
                unread_count: r.get::<_, i64>(6)? as u64,
                last_message_preview: r.get(7)?,
                last_sender_name: r.get(8)?,
                last_activity_ms: r.get::<_, i64>(9)? as u64,
                draft_preview: r
                    .get::<_, Option<String>>(10)?
                    .map(|b| truncate_preview(&b)),
                local_member_state: local_state_opt.as_deref().map(str_to_member_state),
                membership_change_unconfirmed: r.get::<_, i64>(12)? != 0,
                needs_reinvite: r.get::<_, i64>(13)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// 按会话向前稳定分页拉取消息（按时间/序列正序返回当前页，用于无限向上翻页不跳动）。
    pub fn get_messages(
        &self,
        conversation_id: &str,
        before_seq: Option<i64>,
        limit: usize,
    ) -> CoreResult<MessagePage> {
        let limit = limit.clamp(1, 200);
        let fetch_limit = (limit + 1) as i64;
        let mut raw_rows = Vec::new();
        if let Some(cursor) = before_seq {
            let mut stmt = self.db.conn().prepare(
                "SELECT seq, message_id, conversation_id, conversation_kind, sender_identity_id,
                        sender_device_id, sender_display_name, is_outgoing, is_system,
                        epoch, body, delivery_state, expires_at_ms, created_at_ms
                 FROM messages
                 WHERE conversation_id = ?1 AND deleted_locally = 0 AND seq < ?2
                 ORDER BY seq DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![conversation_id, cursor, fetch_limit],
                row_to_raw_msg,
            )?;
            for item in rows {
                raw_rows.push(item?);
            }
        } else {
            let mut stmt = self.db.conn().prepare(
                "SELECT seq, message_id, conversation_id, conversation_kind, sender_identity_id,
                        sender_device_id, sender_display_name, is_outgoing, is_system,
                        epoch, body, delivery_state, expires_at_ms, created_at_ms
                 FROM messages
                 WHERE conversation_id = ?1 AND deleted_locally = 0
                 ORDER BY seq DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![conversation_id, fetch_limit], row_to_raw_msg)?;
            for item in rows {
                raw_rows.push(item?);
            }
        }

        let has_more = raw_rows.len() > limit;
        if has_more {
            raw_rows.truncate(limit);
        }
        raw_rows.reverse();

        let mut items = Vec::with_capacity(raw_rows.len());
        for rm in raw_rows {
            items.push(enrich_message_view(self.db.conn(), rm)?);
        }
        let oldest_seq = items.first().map(|m| m.seq);

        Ok(MessagePage {
            conversation_id: conversation_id.to_string(),
            items,
            oldest_seq,
            has_more,
        })
    }

    /// 读取单条消息完整视图。
    pub fn get_message_view(&self, message_id: &str) -> CoreResult<Option<MessageView>> {
        let rm = self
            .db
            .conn()
            .query_row(
                "SELECT seq, message_id, conversation_id, conversation_kind, sender_identity_id,
                        sender_device_id, sender_display_name, is_outgoing, is_system,
                        epoch, body, delivery_state, expires_at_ms, created_at_ms
                 FROM messages
                 WHERE message_id = ?1 AND deleted_locally = 0",
                params![message_id],
                row_to_raw_msg,
            )
            .optional()?;
        match rm {
            Some(r) => Ok(Some(enrich_message_view(self.db.conn(), r)?)),
            None => Ok(None),
        }
    }

    /// 查询单条消息的 7 天寄存边界、双驿站副本状态及群消息冻结收件人逐台设备状态。
    pub fn get_message_delivery_detail(
        &self,
        message_id: &str,
    ) -> CoreResult<MessageDeliveryDetail> {
        let msg = self
            .get_message_view(message_id)?
            .ok_or_else(|| CoreError::NotFound(format!("消息不存在: {message_id}")))?;

        let mut recipients = Vec::new();
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT rs.identity_id, rs.device_id, rs.state, rs.updated_at_ms,
                        COALESCE(
                            (SELECT gm.display_name FROM group_members gm
                             JOIN groups g ON g.group_id = gm.group_id
                             WHERE g.conversation_id = rs.conversation_id AND gm.identity_id = rs.identity_id
                             LIMIT 1),
                            (SELECT ct.display_name FROM contacts ct WHERE ct.identity_id = rs.identity_id LIMIT 1),
                            rs.identity_id
                        )
                 FROM recipient_snapshots rs
                 WHERE rs.message_id = ?1
                 ORDER BY rs.identity_id ASC",
            )?;
            let rows = stmt.query_map(params![message_id], |r| {
                let st = str_to_replica_state(&r.get::<_, String>(2)?);
                Ok(FrozenRecipientDetail {
                    identity_id: r.get(0)?,
                    device_id: r.get(1)?,
                    display_name: r.get(4)?,
                    state: st,
                    state_label: st.detail_display_label().to_string(),
                    updated_at_ms: r.get::<_, i64>(3)? as u64,
                })
            })?;
            for item in rows {
                recipients.push(item?);
            }
        }

        let mut relay_replicas = Vec::new();
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT relay_id, relay_base_url, target_device_id, status, attempts,
                        accepted_at_ms, effective_expires_at_ms, last_error
                 FROM outbox
                 WHERE message_id = ?1
                 ORDER BY target_device_id ASC, relay_id ASC",
            )?;
            let rows = stmt.query_map(params![message_id], |r| {
                Ok(RelayReplicaDetail {
                    relay_id: r.get(0)?,
                    relay_base_url: r.get(1)?,
                    target_device_id: r.get(2)?,
                    status: r.get(3)?,
                    attempts: r.get::<_, i64>(4)? as u32,
                    accepted_at_ms: r.get::<_, Option<i64>>(5)?.map(|v| v as u64),
                    effective_expires_at_ms: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
                    last_error: r.get(7)?,
                })
            })?;
            for item in rows {
                relay_replicas.push(item?);
            }
        }

        // 若双站副本中至少 1 站已接纳但另有 1 站尚未接纳（pending/failed_retryable），记录单站降级详情
        let accepted_cnt = relay_replicas
            .iter()
            .filter(|r| r.status == "accepted")
            .count();
        let unaccepted_cnt = relay_replicas
            .iter()
            .filter(|r| r.status != "accepted" && r.status != "cancelled")
            .count();
        let degraded_single_relay = accepted_cnt > 0 && unaccepted_cnt > 0;

        Ok(MessageDeliveryDetail {
            message_id: msg.message_id,
            conversation_id: msg.conversation_id,
            conversation_kind: msg.conversation_kind,
            delivery_state: msg.delivery_state,
            delivery_label: msg.delivery_label,
            expires_at_ms: msg.expires_at_ms,
            degraded_single_relay,
            recipients,
            relay_replicas,
        })
    }

    /// 纯本地加密库全文搜索（仅在 SQLCipher 内执行，绝不发送任何查询至驿站）。
    pub fn search_local_messages(
        &self,
        query: &str,
        conversation_id: Option<&str>,
        limit: usize,
    ) -> CoreResult<Vec<MessageView>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", trimmed.replace('%', "\\%").replace('_', "\\_"));
        let limit = limit.clamp(1, 200) as i64;
        let mut raw_rows = Vec::new();
        if let Some(cid) = conversation_id {
            let mut stmt = self.db.conn().prepare(
                "SELECT seq, message_id, conversation_id, conversation_kind, sender_identity_id,
                        sender_device_id, sender_display_name, is_outgoing, is_system,
                        epoch, body, delivery_state, expires_at_ms, created_at_ms
                 FROM messages
                 WHERE conversation_id = ?1 AND deleted_locally = 0 AND is_system = 0
                   AND body LIKE ?2 ESCAPE '\\'
                 ORDER BY seq DESC
                 LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![cid, &pattern, limit], row_to_raw_msg)?;
            for item in rows {
                raw_rows.push(item?);
            }
        } else {
            let mut stmt = self.db.conn().prepare(
                "SELECT seq, message_id, conversation_id, conversation_kind, sender_identity_id,
                        sender_device_id, sender_display_name, is_outgoing, is_system,
                        epoch, body, delivery_state, expires_at_ms, created_at_ms
                 FROM messages
                 WHERE deleted_locally = 0 AND is_system = 0
                   AND body LIKE ?1 ESCAPE '\\'
                 ORDER BY seq DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![&pattern, limit], row_to_raw_msg)?;
            for item in rows {
                raw_rows.push(item?);
            }
        }

        let mut out = Vec::with_capacity(raw_rows.len());
        for rm in raw_rows {
            out.push(enrich_message_view(self.db.conn(), rm)?);
        }
        Ok(out)
    }
}

struct RawMsgRow {
    seq: i64,
    message_id: String,
    conversation_id: String,
    conversation_kind: ConversationKind,
    sender_identity_id: String,
    sender_device_id: String,
    sender_display_name: String,
    is_outgoing: bool,
    is_system: bool,
    epoch: u64,
    body: String,
    delivery_state: MessageDeliveryState,
    expires_at_ms: u64,
    created_at_ms: u64,
}

fn row_to_raw_msg(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawMsgRow> {
    Ok(RawMsgRow {
        seq: r.get(0)?,
        message_id: r.get(1)?,
        conversation_id: r.get(2)?,
        conversation_kind: str_to_conv_kind(&r.get::<_, String>(3)?),
        sender_identity_id: r.get(4)?,
        sender_device_id: r.get(5)?,
        sender_display_name: r.get(6)?,
        is_outgoing: r.get::<_, i64>(7)? != 0,
        is_system: r.get::<_, i64>(8)? != 0,
        epoch: r.get::<_, i64>(9)? as u64,
        body: r.get(10)?,
        delivery_state: str_to_delivery_state(&r.get::<_, String>(11)?),
        expires_at_ms: r.get::<_, i64>(12)? as u64,
        created_at_ms: r.get::<_, i64>(13)? as u64,
    })
}

fn enrich_message_view(conn: &Connection, rm: RawMsgRow) -> CoreResult<MessageView> {
    let (delivered_count, total_recipients): (usize, usize) = if rm.is_outgoing && !rm.is_system {
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM recipient_snapshots WHERE message_id = ?1",
            params![&rm.message_id],
            |r| r.get(0),
        )?;
        let delivered: i64 = conn.query_row(
            "SELECT COUNT(*) FROM recipient_snapshots WHERE message_id = ?1 AND state = 'device_delivered'",
            params![&rm.message_id],
            |r| r.get(0),
        )?;
        (delivered as usize, total as usize)
    } else {
        (0, 0)
    };

    let can_cancel = if rm.is_outgoing && rm.delivery_state == MessageDeliveryState::Pending {
        let attempted: i64 = conn.query_row(
            "SELECT COUNT(*) FROM outbox WHERE message_id = ?1 AND (attempts > 0 OR status = 'accepted')",
            params![&rm.message_id],
            |r| r.get(0),
        )?;
        attempted == 0
    } else {
        false
    };

    let can_resend_as_new = rm.is_outgoing
        && matches!(
            rm.delivery_state,
            MessageDeliveryState::ExpiredUnconfirmed | MessageDeliveryState::RetryableFailure
        );

    let delivery_label = match rm.conversation_kind {
        ConversationKind::Direct => rm.delivery_state.direct_display_label().to_string(),
        ConversationKind::Group => {
            if rm.is_outgoing && !rm.is_system && total_recipients > 0 {
                if delivered_count > 0 {
                    format!("{delivered_count}/{total_recipients} 台成员设备已收到")
                } else {
                    match rm.delivery_state {
                        MessageDeliveryState::Pending => "待发送".into(),
                        MessageDeliveryState::RelayAccepted => {
                            format!("已寄存 · 0/{total_recipients} 台成员设备已收到")
                        }
                        MessageDeliveryState::RetryableFailure => "暂未寄存".into(),
                        MessageDeliveryState::ExpiredUnconfirmed => "未确认送达".into(),
                        MessageDeliveryState::StorageFull => "空间不足，尚未保存".into(),
                        MessageDeliveryState::DeviceDelivered => {
                            format!("{delivered_count}/{total_recipients} 台成员设备已收到")
                        }
                    }
                }
            } else {
                rm.delivery_state.direct_display_label().to_string()
            }
        }
    };

    Ok(MessageView {
        seq: rm.seq,
        message_id: rm.message_id,
        conversation_id: rm.conversation_id,
        conversation_kind: rm.conversation_kind,
        sender_identity_id: rm.sender_identity_id,
        sender_device_id: rm.sender_device_id,
        sender_display_name: rm.sender_display_name,
        is_outgoing: rm.is_outgoing,
        is_system: rm.is_system,
        epoch: rm.epoch,
        body: rm.body,
        delivery_state: rm.delivery_state,
        delivery_label,
        delivered_count,
        total_recipients,
        can_cancel,
        can_resend_as_new,
        expires_at_ms: rm.expires_at_ms,
        created_at_ms: rm.created_at_ms,
    })
}
