//! 真实多成员 OpenMLS 群聊管理、20 人上限校验、权限边界与群主顺序提交队列。
//!
//! 关键安全与业务不变量：
//! - 建群仅从已验证联系人勾选；群主为首名成员；每群最多 20 账号（`active + pending_invites <= 20`）；
//! - 严禁任何人替他人同意入群；受邀者校验 `SignedGroupInvite::verify_for_invitee`，第三人转用必拒；
//! - 仅群主可邀请、取消待处理邀请、移除成员；普通成员越权直接返回 `PermissionDenied`；
//! - 群主顺序提交队列（`pending_group_ops`）确保并发入群/移人/退群基于前序已确认 Epoch 严格串行，重启先恢复，绝不分叉；
//! - 普通成员退群立即本地禁发停提醒并标 `LeavePending`，群主提交移除切新 Epoch 后正式 `Left`；
//! - 群主在尚有其他成员时禁止直接退出；仅剩 2 人仍保持群会话绝不合并为单聊；
//! - 群成员不自动成为联系人，无群外私信权限。

use std::collections::BTreeSet;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use weiyi_protocol::{
    check_group_capacity, decode_ed25519_pubkey, derive_identity_fingerprint,
    format_safety_fingerprint, CiphertextContainer, ContactTrustState, ConversationKind,
    GroupChangeKind, GroupEpochCommitPayload, GroupInviteAcceptPayload, GroupInviteCancelPayload,
    GroupInvitePayload, GroupInviteRejectPayload, GroupLeaveRequestPayload, GroupMemberHint,
    InnerBusinessPayload, InnerEnvelope, InviteState, MemberRole, MemberState, SignedGroupInvite,
    MAX_ENVELOPE_TTL_MS, MAX_GROUP_MEMBERS, MAX_GROUP_NAME_CHARS,
};

use crate::client::{
    enqueue_outbox_for_routes, insert_system_event_message, load_active_group_members,
    load_local_identity, load_mls_bundle, load_peer_routes, member_role_to_str,
    member_state_to_str, mint_signed_self_routes_in_tx, new_opaque_id, str_to_invite_state,
    str_to_member_role, str_to_member_state, str_to_trust_state, verify_and_store_peer_routes,
    WeiYiClient,
};
use crate::error::{CoreError, CoreResult};
use crate::mls::{
    add_members_and_merge, create_mls_group, encrypt_application_message, find_member_leaf_index,
    load_mls_group, parse_and_validate_key_package, remove_members_and_merge,
};
use crate::models::{CoreEvent, GroupDetailView, GroupMemberView, PendingInviteView};

/// 群邀请默认有效期：7 天。
const GROUP_INVITE_TTL_MS: u64 = MAX_ENVELOPE_TTL_MS;

/// 群主待执行变更队列项负载（持久化在 `pending_group_ops.payload_json`）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) enum PendingGroupOpPayload {
    AddMember {
        invite_id: String,
        invitee_display_name: String,
        invitee_pubkey_b64: String,
        key_package_b64: String,
        group_relay_routes: weiyi_protocol::SignedRelayRouteList,
        receipt_relay_routes: weiyi_protocol::SignedRelayRouteList,
    },
    RemoveMember {
        target_display_name: String,
        is_self_leave: bool,
    },
}

impl WeiYiClient {
    /// 发起群聊：仅从已验证联系人选人，群主为首名成员，强制校验 20 人硬上限（含待处理邀请预留名额）。
    pub fn create_group(
        &mut self,
        group_name: &str,
        invitee_identity_ids: &[String],
    ) -> CoreResult<GroupDetailView> {
        let trimmed = group_name.trim();
        let name_len = trimmed.chars().count();
        if name_len == 0 || name_len > MAX_GROUP_NAME_CHARS {
            return Err(CoreError::InvalidState(format!(
                "群名称长度必须在 1..={MAX_GROUP_NAME_CHARS} 字符之间"
            )));
        }
        let now_ms = self.now_ms();
        let expires_at_ms = now_ms.saturating_add(GROUP_INVITE_TTL_MS);

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        // 去重并排除群主自己
        let mut unique_invitees = BTreeSet::new();
        for id in invitee_identity_ids {
            if id != &me.identity_id {
                unique_invitees.insert(id.clone());
            }
        }
        // 硬校验：群主(1) + 初始待处理邀请 <= 20
        check_group_capacity(1, 0, unique_invitees.len())
            .map_err(|_| CoreError::GroupCapacityReached)?;

        // 校验全部受邀者都必须是已验证联系人（严禁向未知或已拉黑对象建群）
        let mut verified_contacts = Vec::with_capacity(unique_invitees.len());
        for peer_id in &unique_invitees {
            let row: Option<(String, String, String, String, Option<String>)> = tx
                .query_row(
                    "SELECT device_id, display_name, identity_pubkey_b64, trust_state, direct_conversation_id
                     FROM contacts WHERE identity_id = ?1",
                    params![peer_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let (peer_dev, peer_name, peer_pub, trust_str, dm_conv_opt) = row.ok_or_else(|| {
                CoreError::InvalidState(format!("只能从已验证联系人发起群聊，未找到: {peer_id}"))
            })?;
            if str_to_trust_state(&trust_str) != ContactTrustState::Verified {
                return Err(CoreError::InvalidState(format!(
                    "联系人 {peer_name} 非已验证状态，无法邀请进群"
                )));
            }
            let dm_conv_id = dm_conv_opt.ok_or_else(|| {
                CoreError::InvalidState(format!("与联系人 {peer_name} 尚未建立单聊加密通道"))
            })?;
            verified_contacts.push((peer_id.clone(), peer_dev, peer_name, peer_pub, dm_conv_id));
        }

        let group_id = new_opaque_id("grp");
        let conv_id = new_opaque_id("conv_grp");
        let mls_gid_bytes = group_id.as_bytes();
        let mls_gid_b64 = STANDARD.encode(mls_gid_bytes);

        // 创建真实 OpenMLS 组（群主为首名成员，Epoch 0）
        let mls_group = create_mls_group(&tx, &bundle, mls_gid_bytes)?;
        let epoch = mls_group.epoch().as_u64();

        tx.execute(
            "INSERT INTO conversations (
                conversation_id, kind, title, peer_identity_id, group_id,
                mls_group_id_b64, current_epoch, unread_count,
                last_message_preview, last_sender_name, last_activity_ms, created_at_ms
             ) VALUES (?1, 'group', ?2, NULL, ?3, ?4, ?5, 0, '', '', ?6, ?6)",
            params![
                &conv_id,
                trimmed,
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
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active', 0, ?7, ?7)",
            params![
                &group_id,
                &conv_id,
                trimmed,
                &me.identity_id,
                &me.device_id,
                epoch as i64,
                now_ms as i64,
            ],
        )?;
        tx.execute(
            "INSERT INTO group_members (
                group_id, identity_id, device_id, display_name, identity_pubkey_b64,
                role, state, joined_epoch, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'owner', 'active', ?6, ?7)",
            params![
                &group_id,
                &me.identity_id,
                &me.device_id,
                &me.display_name,
                &me.pubkey_b64,
                epoch as i64,
                now_ms as i64,
            ],
        )?;

        let member_summary = vec![GroupMemberHint {
            identity_id: me.identity_id.clone(),
            display_name: me.display_name.clone(),
        }];

        // 向每位已验证受邀者经单聊加密通道发送签名群邀请，并计入待处理预留名额
        for (peer_id, peer_dev, peer_name, peer_pub, dm_conv_id) in verified_contacts {
            send_group_invite_over_dm_in_tx(
                &tx,
                &me,
                &bundle,
                &group_id,
                trimmed,
                epoch,
                &member_summary,
                &peer_id,
                &peer_dev,
                &peer_name,
                &peer_pub,
                &dm_conv_id,
                now_ms,
                expires_at_ms,
            )?;
        }

        let _ = insert_system_event_message(
            &tx,
            &conv_id,
            ConversationKind::Group,
            epoch,
            &format!("{} 创建了群聊「{}」", me.display_name, trimmed),
            now_ms,
        )?;
        tx.commit()?;

        self.get_group_detail(&group_id)
    }

    /// 群主向已验证联系人发出（或刷新）群邀请；严格校验 `active + pending + 1 <= 20`。
    pub fn invite_to_group(
        &mut self,
        group_id: &str,
        invitee_identity_id: &str,
    ) -> CoreResult<PendingInviteView> {
        let now_ms = self.now_ms();
        let expires_at_ms = now_ms.saturating_add(GROUP_INVITE_TTL_MS);

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let (group_name, owner_id, current_epoch): (String, String, i64) = tx
            .query_row(
                "SELECT group_name, owner_identity_id, current_epoch FROM groups WHERE group_id = ?1",
                params![group_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| CoreError::NotFound(format!("群不存在: {group_id}")))?;
        if owner_id != me.identity_id {
            return Err(CoreError::PermissionDenied(
                "只有群主可以邀请新成员入群".into(),
            ));
        }

        // 先将已过期未处理的邀请状态刷新为 expired，释放过期占位
        tx.execute(
            "UPDATE invites SET state = 'expired', updated_at_ms = ?1
             WHERE group_id = ?2 AND kind = 'group_outgoing' AND state = 'pending' AND expires_at_ms <= ?1",
            params![now_ms as i64, group_id],
        )?;

        // 检查目标是否已是活跃成员或已有未过期待处理邀请
        let already_active: i64 = tx.query_row(
            "SELECT COUNT(*) FROM group_members
             WHERE group_id = ?1 AND identity_id = ?2 AND state IN ('active', 'leave_pending')",
            params![group_id, invitee_identity_id],
            |r| r.get(0),
        )?;
        if already_active > 0 {
            return Err(CoreError::InvalidState(
                "该联系人已在群内，无需重复邀请".into(),
            ));
        }
        let already_pending: i64 = tx.query_row(
            "SELECT COUNT(*) FROM invites
             WHERE group_id = ?1 AND kind = 'group_outgoing'
               AND peer_identity_id = ?2 AND state = 'pending'",
            params![group_id, invitee_identity_id],
            |r| r.get(0),
        )?;
        if already_pending > 0 {
            return Err(CoreError::InvalidState(
                "该联系人已有待处理群邀请，请等待其响应或先取消旧邀请".into(),
            ));
        }

        // 硬检查 20 人上限（已加入活跃人数 + 待处理邀请预留名额 + 1 <= 20）
        let active_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM group_members
             WHERE group_id = ?1 AND state IN ('active', 'leave_pending')",
            params![group_id],
            |r| r.get(0),
        )?;
        let pending_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM invites
             WHERE group_id = ?1 AND kind = 'group_outgoing' AND state = 'pending'",
            params![group_id],
            |r| r.get(0),
        )?;
        check_group_capacity(active_count as usize, pending_count as usize, 1)
            .map_err(|_| CoreError::GroupCapacityReached)?;

        // 校验目标必须是已验证联系人
        let contact_row: Option<(String, String, String, String, Option<String>)> = tx
            .query_row(
                "SELECT device_id, display_name, identity_pubkey_b64, trust_state, direct_conversation_id
                 FROM contacts WHERE identity_id = ?1",
                params![invitee_identity_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let (peer_dev, peer_name, peer_pub, trust_str, dm_conv_opt) =
            contact_row.ok_or_else(|| {
                CoreError::InvalidState(format!(
                    "只能邀请已验证联系人进群，未找到: {invitee_identity_id}"
                ))
            })?;
        if str_to_trust_state(&trust_str) != ContactTrustState::Verified {
            return Err(CoreError::InvalidState(format!(
                "联系人 {peer_name} 非已验证状态，不可邀请"
            )));
        }
        let dm_conv_id = dm_conv_opt
            .ok_or_else(|| CoreError::InvalidState("与目标联系人尚未建立单聊加密会话".into()))?;

        let member_summary = load_group_member_hints(&tx, group_id)?;
        let invite_id = send_group_invite_over_dm_in_tx(
            &tx,
            &me,
            &bundle,
            group_id,
            &group_name,
            current_epoch as u64,
            &member_summary,
            invitee_identity_id,
            &peer_dev,
            &peer_name,
            &peer_pub,
            &dm_conv_id,
            now_ms,
            expires_at_ms,
        )?;
        tx.commit()?;

        let fp = decode_ed25519_pubkey(&peer_pub)
            .ok()
            .map(|vk| format_safety_fingerprint(&derive_identity_fingerprint(&vk.to_bytes())));
        self.push_event(CoreEvent::InviteUpdated {
            invite_id: invite_id.clone(),
            kind: "group_outgoing".into(),
            state: InviteState::Pending,
        });

        Ok(PendingInviteView {
            invite_id,
            kind: "group_outgoing".into(),
            group_id: Some(group_id.to_string()),
            group_name: Some(group_name),
            peer_identity_id: Some(invitee_identity_id.to_string()),
            peer_display_name: Some(peer_name),
            safety_fingerprint: fp,
            state: InviteState::Pending,
            created_at_ms: now_ms,
            expires_at_ms,
        })
    }

    /// 群主取消待处理群邀请并释放预留名额。
    pub fn cancel_group_invite(&mut self, group_id: &str, invite_id: &str) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let owner_id: String = tx
            .query_row(
                "SELECT owner_identity_id FROM groups WHERE group_id = ?1",
                params![group_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| CoreError::NotFound(format!("群不存在: {group_id}")))?;
        if owner_id != me.identity_id {
            return Err(CoreError::PermissionDenied(
                "只有群主可以取消待处理群邀请".into(),
            ));
        }

        let peer_id: String = tx
            .query_row(
                "SELECT peer_identity_id FROM invites
                 WHERE invite_id = ?1 AND group_id = ?2 AND kind = 'group_outgoing' AND state = 'pending'",
                params![invite_id, group_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten()
            .ok_or_else(|| CoreError::NotFound(format!("未找到待处理群邀请: {invite_id}")))?;

        tx.execute(
            "UPDATE invites SET state = 'cancelled', updated_at_ms = ?1 WHERE invite_id = ?2",
            params![now_ms as i64, invite_id],
        )?;

        // 若单聊通道仍在，通知受邀者邀请已取消
        if let Some((peer_dev, dm_conv_id)) = load_contact_dm(&tx, &peer_id)? {
            let cancel_payload = InnerEnvelope::new(InnerBusinessPayload::GroupInviteCancel(
                GroupInviteCancelPayload {
                    group_id: group_id.to_string(),
                    invite_id: invite_id.to_string(),
                    owner_identity_id: me.identity_id.clone(),
                    cancelled_at_ms: now_ms,
                },
            ));
            let _ = enqueue_dm_inner_envelope(
                &tx,
                &bundle,
                &dm_conv_id,
                &peer_id,
                &peer_dev,
                &cancel_payload,
                now_ms,
            );
        }
        tx.commit()?;

        self.push_event(CoreEvent::InviteUpdated {
            invite_id: invite_id.to_string(),
            kind: "group_outgoing".into(),
            state: InviteState::Cancelled,
        });
        Ok(())
    }

    /// 受邀者本人接受群邀请（严格验签并校验绑定至本机身份，防第三人转用；提交新鲜 KeyPackage 与签名路由）。
    pub fn accept_group_invite(
        &mut self,
        group_id: &str,
        invite_id: &str,
    ) -> CoreResult<PendingInviteView> {
        let now_ms = self.now_ms();
        let relays = self.load_enabled_relays()?;
        if relays.is_empty() {
            return Err(CoreError::InvalidState(
                "接受群邀请前请先配置至少一个自托管收件驿站".into(),
            ));
        }

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT payload_json, state FROM invites
                 WHERE invite_id = ?1 AND group_id = ?2 AND kind = 'group_incoming'",
                params![invite_id, group_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (payload_json, state_str) =
            row.ok_or_else(|| CoreError::NotFound(format!("未找到入群邀请: {invite_id}")))?;
        if str_to_invite_state(&state_str) != InviteState::Pending {
            return Err(CoreError::InvalidState("该群邀请已处理、取消或过期".into()));
        }

        let signed: SignedGroupInvite =
            serde_json::from_str(&payload_json).map_err(|e| CoreError::Codec(e.to_string()))?;

        // 从已验证联系人读取群主公钥（不信任未验证公钥），严格验证受邀者绑定本人（防 D 转用发给 C 的邀请！）
        let (owner_pub_b64, owner_dev, dm_conv_id): (String, String, String) = tx
            .query_row(
                "SELECT identity_pubkey_b64, device_id, direct_conversation_id
                 FROM contacts WHERE identity_id = ?1",
                params![&signed.payload.owner_identity_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| {
                CoreError::InvalidInviteOrRoute("邀请人不是本机已验证联系人，拒绝接受".into())
            })?;
        if dm_conv_id.is_empty() {
            return Err(CoreError::InvalidState("缺少与群主的单聊加密通道".into()));
        }
        let owner_vk = decode_ed25519_pubkey(&owner_pub_b64)?;
        signed.verify_for_invitee(&owner_vk.to_bytes(), &me.identity_id, now_ms)?;

        // 生成单次使用 KeyPackage + 签发群收件路由与群定向回执专用路由
        let kp_bytes = bundle.generate_key_package_bytes(&tx)?;
        let group_routes = mint_signed_self_routes_in_tx(
            &tx,
            &relays,
            "group",
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;
        let receipt_routes = mint_signed_self_routes_in_tx(
            &tx,
            &relays,
            "group_receipt",
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;

        let accept = InnerEnvelope::new(InnerBusinessPayload::GroupInviteAccept(
            GroupInviteAcceptPayload {
                group_id: group_id.to_string(),
                invite_id: invite_id.to_string(),
                invitee_identity_id: me.identity_id.clone(),
                invitee_device_id: me.device_id.clone(),
                key_package_b64: STANDARD.encode(kp_bytes),
                group_relay_routes: group_routes,
                receipt_relay_routes: receipt_routes,
                accepted_at_ms: now_ms,
            },
        ));
        enqueue_dm_inner_envelope(
            &tx,
            &bundle,
            &dm_conv_id,
            &signed.payload.owner_identity_id,
            &owner_dev,
            &accept,
            now_ms,
        )?;

        tx.execute(
            "UPDATE invites SET state = 'accepted', updated_at_ms = ?1 WHERE invite_id = ?2",
            params![now_ms as i64, invite_id],
        )?;
        tx.commit()?;

        self.push_event(CoreEvent::InviteUpdated {
            invite_id: invite_id.to_string(),
            kind: "group_incoming".into(),
            state: InviteState::Accepted,
        });

        Ok(PendingInviteView {
            invite_id: invite_id.to_string(),
            kind: "group_incoming".into(),
            group_id: Some(group_id.to_string()),
            group_name: Some(signed.payload.group_name),
            peer_identity_id: Some(signed.payload.owner_identity_id),
            peer_display_name: None,
            safety_fingerprint: None,
            state: InviteState::Accepted,
            created_at_ms: signed.payload.issued_at_ms,
            expires_at_ms: signed.payload.expires_at_ms,
        })
    }

    /// 验证并尝试处理外部伪造/转用的群邀请（显式验证入口，供测试与入站防御复用）。
    pub fn try_accept_raw_signed_group_invite(&self, signed: &SignedGroupInvite) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let me = load_local_identity(self.db.conn())?;
        let owner_vk = decode_ed25519_pubkey(&signed.payload.owner_identity_pubkey_b64)?;
        signed.verify_for_invitee(&owner_vk.to_bytes(), &me.identity_id, now_ms)?;
        Ok(())
    }

    /// 受邀者拒绝群邀请。
    pub fn reject_group_invite(&mut self, group_id: &str, invite_id: &str) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT payload_json, state FROM invites
                 WHERE invite_id = ?1 AND group_id = ?2 AND kind = 'group_incoming'",
                params![invite_id, group_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (payload_json, state_str) =
            row.ok_or_else(|| CoreError::NotFound(format!("未找到入群邀请: {invite_id}")))?;
        if str_to_invite_state(&state_str) != InviteState::Pending {
            return Err(CoreError::InvalidState("该群邀请已处理".into()));
        }
        let signed: SignedGroupInvite =
            serde_json::from_str(&payload_json).map_err(|e| CoreError::Codec(e.to_string()))?;

        tx.execute(
            "UPDATE invites SET state = 'rejected', updated_at_ms = ?1 WHERE invite_id = ?2",
            params![now_ms as i64, invite_id],
        )?;

        if let Some((owner_dev, dm_conv_id)) =
            load_contact_dm(&tx, &signed.payload.owner_identity_id)?
        {
            let rej = InnerEnvelope::new(InnerBusinessPayload::GroupInviteReject(
                GroupInviteRejectPayload {
                    group_id: group_id.to_string(),
                    invite_id: invite_id.to_string(),
                    invitee_identity_id: me.identity_id.clone(),
                    rejected_at_ms: now_ms,
                },
            ));
            let _ = enqueue_dm_inner_envelope(
                &tx,
                &bundle,
                &dm_conv_id,
                &signed.payload.owner_identity_id,
                &owner_dev,
                &rej,
                now_ms,
            );
        }
        tx.commit()?;

        self.push_event(CoreEvent::InviteUpdated {
            invite_id: invite_id.to_string(),
            kind: "group_incoming".into(),
            state: InviteState::Rejected,
        });
        Ok(())
    }

    /// 群主移除成员：严查群主权限（普通成员调用必拒且不改成员表），排队并顺序提交新 EpochCommit。
    pub fn remove_group_member(
        &mut self,
        group_id: &str,
        target_identity_id: &str,
    ) -> CoreResult<GroupDetailView> {
        let now_ms = self.now_ms();
        {
            let tx = self
                .db
                .conn_mut()
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let me = load_local_identity(&tx)?;
            let owner_id: String = tx
                .query_row(
                    "SELECT owner_identity_id FROM groups WHERE group_id = ?1",
                    params![group_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| CoreError::NotFound(format!("群不存在: {group_id}")))?;
            if owner_id != me.identity_id {
                return Err(CoreError::PermissionDenied(
                    "普通成员无权移除其他群成员".into(),
                ));
            }
            if target_identity_id == me.identity_id {
                return Err(CoreError::PermissionDenied(
                    "首版不支持群主移除自己或转让群主".into(),
                ));
            }
            let row: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT device_id, display_name, state FROM group_members
                     WHERE group_id = ?1 AND identity_id = ?2",
                    params![group_id, target_identity_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (target_dev, target_name, state_str) = row.ok_or_else(|| {
                CoreError::NotFound(format!("群内未找到成员: {target_identity_id}"))
            })?;
            let st = str_to_member_state(&state_str);
            if !matches!(st, MemberState::Active | MemberState::LeavePending) {
                return Err(CoreError::InvalidState("该成员已不在活跃成员列表中".into()));
            }
            let op_payload = PendingGroupOpPayload::RemoveMember {
                target_display_name: target_name,
                is_self_leave: false,
            };
            let json =
                serde_json::to_string(&op_payload).map_err(|e| CoreError::Codec(e.to_string()))?;
            tx.execute(
                "INSERT INTO pending_group_ops (
                    group_id, op_kind, target_identity_id, target_device_id,
                    payload_json, state, created_at_ms
                 ) VALUES (?1, 'remove_member', ?2, ?3, ?4, 'queued', ?5)",
                params![
                    group_id,
                    target_identity_id,
                    target_dev,
                    json,
                    now_ms as i64
                ],
            )?;
            tx.commit()?;
        }

        // 群主立即按序执行队列，生成并持久化新 EpochCommit
        self.process_pending_group_ops()?;
        self.get_group_detail(group_id)
    }

    /// 退出群聊：
    /// - 群主在尚有其他成员时严禁退出；
    /// - 普通成员立即本机标 `LeavePending` 禁发停提醒，并向群主发送退群请求等待提交移除 Commit。
    pub fn request_leave_group(&mut self, group_id: &str) -> CoreResult<GroupDetailView> {
        let now_ms = self.now_ms();
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let row: Option<(String, String, String, i64, String)> = tx
            .query_row(
                "SELECT conversation_id, owner_identity_id, owner_device_id, current_epoch, local_member_state
                 FROM groups WHERE group_id = ?1",
                params![group_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let (conv_id, owner_id, owner_dev, current_epoch, local_state_str) =
            row.ok_or_else(|| CoreError::NotFound(format!("群不存在: {group_id}")))?;

        let active_others: i64 = tx.query_row(
            "SELECT COUNT(*) FROM group_members
             WHERE group_id = ?1 AND identity_id != ?2 AND state IN ('active', 'leave_pending')",
            params![group_id, &me.identity_id],
            |r| r.get(0),
        )?;
        if owner_id == me.identity_id {
            if active_others > 0 {
                return Err(CoreError::PermissionDenied(
                    "尚有其他群成员时，首版禁止群主直接退群或转让群主".into(),
                ));
            }
            // 仅剩群主 1 人时允许解散/退出本机
            tx.execute(
                "UPDATE groups SET local_member_state = 'left', updated_at_ms = ?1 WHERE group_id = ?2",
                params![now_ms as i64, group_id],
            )?;
            tx.execute(
                "UPDATE group_members SET state = 'left', updated_at_ms = ?1
                 WHERE group_id = ?2 AND identity_id = ?3",
                params![now_ms as i64, group_id, &me.identity_id],
            )?;
            let _ = insert_system_event_message(
                &tx,
                &conv_id,
                ConversationKind::Group,
                current_epoch as u64,
                "您已退出该群，本地历史已保留",
                now_ms,
            )?;
            tx.commit()?;
            return self.get_group_detail(group_id);
        }

        if str_to_member_state(&local_state_str) != MemberState::Active {
            return Err(CoreError::InvalidState(
                "当前已处于退群待生效或已退出状态".into(),
            ));
        }

        // 先通过当前群 OpenMLS 组（或与群主路由）加密发出 GroupLeaveRequest
        let mls_gid_b64: String = tx.query_row(
            "SELECT mls_group_id_b64 FROM conversations WHERE conversation_id = ?1",
            params![&conv_id],
            |r| r.get(0),
        )?;
        let mls_gid_bytes = STANDARD
            .decode(&mls_gid_b64)
            .map_err(|e| CoreError::Codec(e.to_string()))?;
        let mut mls_group = load_mls_group(&tx, &mls_gid_bytes)?;
        let leave_env = InnerEnvelope::new(InnerBusinessPayload::GroupLeaveRequest(
            GroupLeaveRequestPayload {
                group_id: group_id.to_string(),
                requester_identity_id: me.identity_id.clone(),
                requester_device_id: me.device_id.clone(),
                current_epoch: mls_group.epoch().as_u64(),
                requested_at_ms: now_ms,
            },
        ));
        let inner_bytes =
            serde_json::to_vec(&leave_env).map_err(|e| CoreError::Codec(e.to_string()))?;
        let (mls_ct, used_epoch) =
            encrypt_application_message(&tx, &mut mls_group, &bundle, &inner_bytes)?;
        let container = CiphertextContainer::MlsApplication {
            group_id_hint_b64: mls_gid_b64,
            mls_message_b64: STANDARD.encode(mls_ct),
        };
        let blob = serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;

        if let Some(owner_routes) = load_peer_routes(&tx, &owner_id, &owner_dev, "group")? {
            enqueue_outbox_for_routes(
                &tx,
                None,
                &conv_id,
                "mls_application",
                Some(&owner_id),
                &owner_dev,
                &owner_routes,
                false,
                &blob,
                now_ms.saturating_add(MAX_ENVELOPE_TTL_MS),
                now_ms,
            )?;
        }

        // 本机立即进入 LeavePending（立刻停发、停提醒），等待群主提交移除 EpochCommit 后正式退出
        tx.execute(
            "UPDATE groups SET local_member_state = 'leave_pending', updated_at_ms = ?1 WHERE group_id = ?2",
            params![now_ms as i64, group_id],
        )?;
        tx.execute(
            "UPDATE group_members SET state = 'leave_pending', updated_at_ms = ?1
             WHERE group_id = ?2 AND identity_id = ?3",
            params![now_ms as i64, group_id, &me.identity_id],
        )?;
        let _ = insert_system_event_message(
            &tx,
            &conv_id,
            ConversationKind::Group,
            used_epoch,
            "已发起退群（退群待生效），本机已停止发送与提醒",
            now_ms,
        )?;
        tx.commit()?;

        self.get_group_detail(group_id)
    }

    /// 群主顺序提交队列处理器：按 `op_seq ASC` 逐条基于前序已确认 Epoch 提交变更，绝不分叉。
    /// 群主重启后会在 `sync_now` 开头自动恢复未完成队列。
    pub fn process_pending_group_ops(&mut self) -> CoreResult<usize> {
        let mut committed = 0usize;
        let now_ms = self.now_ms();
        let relays = self.load_enabled_relays()?;

        loop {
            // 每次只取一条最早的 queued 操作，在独立原子事务内推进 1 个 Epoch
            let next_op: Option<(i64, String, String, String, String, String)> = self
                .db
                .conn()
                .query_row(
                    "SELECT op_seq, group_id, op_kind, target_identity_id, target_device_id, payload_json
                     FROM pending_group_ops
                     WHERE state = 'queued'
                     ORDER BY op_seq ASC
                     LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()?;

            let Some((op_seq, group_id, _op_kind, target_id, target_dev, payload_json)) = next_op
            else {
                break;
            };

            let payload: PendingGroupOpPayload =
                serde_json::from_str(&payload_json).map_err(|e| CoreError::Codec(e.to_string()))?;

            let ev_opt: Option<CoreEvent>;
            {
                let tx = self
                    .db
                    .conn_mut()
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let me = load_local_identity(&tx)?;
                let bundle = load_mls_bundle(&tx, &me)?;

                let group_row: Option<(String, String, String, i64)> = tx
                    .query_row(
                        "SELECT conversation_id, group_name, owner_identity_id, current_epoch
                         FROM groups WHERE group_id = ?1",
                        params![&group_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((conv_id, _group_name, owner_id, _prev_epoch_db)) = group_row else {
                    tx.execute(
                        "UPDATE pending_group_ops SET state = 'rejected' WHERE op_seq = ?1",
                        params![op_seq],
                    )?;
                    tx.commit()?;
                    continue;
                };
                if owner_id != me.identity_id {
                    tx.execute(
                        "UPDATE pending_group_ops SET state = 'rejected' WHERE op_seq = ?1",
                        params![op_seq],
                    )?;
                    tx.commit()?;
                    continue;
                }

                let mls_gid_b64: String = tx.query_row(
                    "SELECT mls_group_id_b64 FROM conversations WHERE conversation_id = ?1",
                    params![&conv_id],
                    |r| r.get(0),
                )?;
                let mls_gid_bytes = STANDARD
                    .decode(&mls_gid_b64)
                    .map_err(|e| CoreError::Codec(e.to_string()))?;
                let mut mls_group = load_mls_group(&tx, &mls_gid_bytes)?;
                let prev_epoch = mls_group.epoch().as_u64();

                // 先收集变更前已有活跃成员（用于接收本步 MlsCommit）
                let existing_members = load_active_group_members(&tx, &group_id)?;
                let expires_at_ms = now_ms.saturating_add(MAX_ENVELOPE_TTL_MS);

                match payload {
                    PendingGroupOpPayload::AddMember {
                        invite_id,
                        invitee_display_name,
                        invitee_pubkey_b64,
                        key_package_b64,
                        group_relay_routes,
                        receipt_relay_routes,
                    } => {
                        // 复核 20 人硬上限与未重复加入
                        let already_active: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM group_members
                             WHERE group_id = ?1 AND identity_id = ?2 AND state IN ('active', 'leave_pending')",
                            params![&group_id, &target_id],
                            |r| r.get(0),
                        )?;
                        let active_cnt: i64 = tx.query_row(
                            "SELECT COUNT(*) FROM group_members
                             WHERE group_id = ?1 AND state IN ('active', 'leave_pending')",
                            params![&group_id],
                            |r| r.get(0),
                        )?;
                        if already_active > 0 || active_cnt as usize >= MAX_GROUP_MEMBERS {
                            tx.execute(
                                "UPDATE pending_group_ops SET state = 'rejected' WHERE op_seq = ?1",
                                params![op_seq],
                            )?;
                            tx.commit()?;
                            continue;
                        }

                        // 验证受邀者签名路由并持久化
                        let target_vk = decode_ed25519_pubkey(&invitee_pubkey_b64)?;
                        verify_and_store_peer_routes(
                            &tx,
                            &target_id,
                            &target_vk.to_bytes(),
                            "group",
                            &group_relay_routes,
                            now_ms,
                            self.allow_insecure_localhost,
                        )?;
                        verify_and_store_peer_routes(
                            &tx,
                            &target_id,
                            &target_vk.to_bytes(),
                            "group_receipt",
                            &receipt_relay_routes,
                            now_ms,
                            self.allow_insecure_localhost,
                        )?;

                        let kp_bytes = STANDARD
                            .decode(&key_package_b64)
                            .map_err(|e| CoreError::Codec(e.to_string()))?;
                        let kp = parse_and_validate_key_package(&tx, &kp_bytes)?;
                        let (commit_bytes, welcome_bytes, new_epoch) =
                            add_members_and_merge(&tx, &mut mls_group, &bundle, &[kp])?;

                        // 更新成员表与邀请状态
                        tx.execute(
                            "INSERT INTO group_members (
                                group_id, identity_id, device_id, display_name, identity_pubkey_b64,
                                role, state, joined_epoch, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, 'member', 'active', ?6, ?7)
                             ON CONFLICT(group_id, identity_id) DO UPDATE SET
                                device_id = excluded.device_id,
                                display_name = excluded.display_name,
                                identity_pubkey_b64 = excluded.identity_pubkey_b64,
                                state = 'active',
                                joined_epoch = excluded.joined_epoch,
                                updated_at_ms = excluded.updated_at_ms",
                            params![
                                &group_id,
                                &target_id,
                                &target_dev,
                                &invitee_display_name,
                                &invitee_pubkey_b64,
                                new_epoch as i64,
                                now_ms as i64,
                            ],
                        )?;
                        tx.execute(
                            "UPDATE invites SET state = 'accepted', updated_at_ms = ?1 WHERE invite_id = ?2",
                            params![now_ms as i64, &invite_id],
                        )?;
                        tx.execute(
                            "UPDATE groups SET current_epoch = ?1, updated_at_ms = ?2 WHERE group_id = ?3",
                            params![new_epoch as i64, now_ms as i64, &group_id],
                        )?;
                        tx.execute(
                            "UPDATE conversations SET current_epoch = ?1 WHERE conversation_id = ?2",
                            params![new_epoch as i64, &conv_id],
                        )?;
                        let commit_id = new_opaque_id("cmt");
                        tx.execute(
                            "INSERT INTO epoch_commits (
                                group_id, new_epoch, commit_id, previous_epoch,
                                change_kind, affected_identity_id, committed_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, 'member_added', ?5, ?6)",
                            params![
                                &group_id,
                                new_epoch as i64,
                                &commit_id,
                                prev_epoch as i64,
                                &target_id,
                                now_ms as i64,
                            ],
                        )?;

                        // 1) 向原有活跃成员（不含群主自己）发送 MlsCommit（推进 Epoch）
                        let commit_container = CiphertextContainer::MlsCommit {
                            group_id_hint_b64: mls_gid_b64.clone(),
                            epoch: prev_epoch,
                            mls_commit_b64: STANDARD.encode(&commit_bytes),
                        };
                        let commit_blob = serde_json::to_vec(&commit_container)
                            .map_err(|e| CoreError::Codec(e.to_string()))?;
                        for (mem_id, mem_dev) in &existing_members {
                            if mem_dev == &me.device_id {
                                continue;
                            }
                            if let Some(routes) = load_peer_routes(&tx, mem_id, mem_dev, "group")? {
                                enqueue_outbox_for_routes(
                                    &tx,
                                    None,
                                    &conv_id,
                                    "mls_commit",
                                    Some(mem_id),
                                    mem_dev,
                                    &routes,
                                    false,
                                    &commit_blob,
                                    expires_at_ms,
                                    now_ms,
                                )?;
                            }
                        }

                        // 2) 向新成员发送 MlsWelcome（内含棘轮树，直接加入 new_epoch）
                        let welcome_container = CiphertextContainer::MlsWelcome {
                            mls_welcome_b64: STANDARD.encode(&welcome_bytes),
                            ratchet_tree_b64: None,
                        };
                        let welcome_blob = serde_json::to_vec(&welcome_container)
                            .map_err(|e| CoreError::Codec(e.to_string()))?;
                        enqueue_outbox_for_routes(
                            &tx,
                            None,
                            &conv_id,
                            "mls_welcome",
                            Some(&target_id),
                            &target_dev,
                            &group_relay_routes,
                            false,
                            &welcome_blob,
                            expires_at_ms,
                            now_ms,
                        )?;

                        // 3) 在 new_epoch 下用 OpenMLS 加密一条 GroupEpochCommit 通知全群（含全部成员最新签名路由与群回执路由）
                        let all_member_routes = collect_all_group_member_routes_in_tx(
                            &tx,
                            &group_id,
                            &relays,
                            now_ms,
                            self.allow_insecure_localhost,
                        )?;
                        let meta_env = InnerEnvelope::new(InnerBusinessPayload::GroupEpochCommit(
                            GroupEpochCommitPayload {
                                group_id: group_id.clone(),
                                previous_epoch: prev_epoch,
                                new_epoch,
                                commit_id,
                                change_kind: GroupChangeKind::MemberAdded,
                                affected_identity_id: Some(target_id.clone()),
                                committed_at_ms: now_ms,
                                mls_commit_b64: STANDARD.encode(&commit_bytes),
                                mls_welcome_b64: None,
                                member_routes: all_member_routes,
                            },
                        ));
                        let meta_bytes = serde_json::to_vec(&meta_env)
                            .map_err(|e| CoreError::Codec(e.to_string()))?;
                        let (meta_ct, _) =
                            encrypt_application_message(&tx, &mut mls_group, &bundle, &meta_bytes)?;
                        let meta_container = CiphertextContainer::MlsApplication {
                            group_id_hint_b64: mls_gid_b64.clone(),
                            mls_message_b64: STANDARD.encode(meta_ct),
                        };
                        let meta_blob = serde_json::to_vec(&meta_container)
                            .map_err(|e| CoreError::Codec(e.to_string()))?;

                        let post_members = load_active_group_members(&tx, &group_id)?;
                        for (mem_id, mem_dev) in &post_members {
                            if mem_dev == &me.device_id {
                                continue;
                            }
                            if let Some(routes) = load_peer_routes(&tx, mem_id, mem_dev, "group")? {
                                enqueue_outbox_for_routes(
                                    &tx,
                                    None,
                                    &conv_id,
                                    "mls_application",
                                    Some(mem_id),
                                    mem_dev,
                                    &routes,
                                    false,
                                    &meta_blob,
                                    expires_at_ms,
                                    now_ms,
                                )?;
                            }
                        }

                        // 若群主本会话有未发草稿，标记需成员变化确认
                        mark_draft_membership_changed_if_present(&tx, &conv_id)?;

                        let summary = format!("{invitee_display_name} 加入了群聊");
                        let _ = insert_system_event_message(
                            &tx,
                            &conv_id,
                            ConversationKind::Group,
                            new_epoch,
                            &summary,
                            now_ms,
                        )?;
                        tx.execute(
                            "UPDATE pending_group_ops SET state = 'done' WHERE op_seq = ?1",
                            params![op_seq],
                        )?;
                        ev_opt = Some(CoreEvent::GroupMembershipChanged {
                            group_id: group_id.clone(),
                            conversation_id: conv_id.clone(),
                            new_epoch,
                            summary,
                        });
                    }
                    PendingGroupOpPayload::RemoveMember {
                        target_display_name,
                        is_self_leave,
                    } => {
                        let mls_ident = format!("{target_id}:{target_dev}").into_bytes();
                        let Some(leaf_idx) = find_member_leaf_index(&mls_group, &mls_ident) else {
                            tx.execute(
                                "UPDATE pending_group_ops SET state = 'rejected' WHERE op_seq = ?1",
                                params![op_seq],
                            )?;
                            tx.commit()?;
                            continue;
                        };
                        let (commit_bytes, new_epoch) =
                            remove_members_and_merge(&tx, &mut mls_group, &bundle, &[leaf_idx])?;

                        let next_state = if is_self_leave {
                            MemberState::Left
                        } else {
                            MemberState::Removed
                        };
                        let change_kind = if is_self_leave {
                            GroupChangeKind::MemberLeft
                        } else {
                            GroupChangeKind::MemberRemoved
                        };

                        tx.execute(
                            "UPDATE group_members SET state = ?1, updated_at_ms = ?2
                             WHERE group_id = ?3 AND identity_id = ?4",
                            params![
                                member_state_to_str(next_state),
                                now_ms as i64,
                                &group_id,
                                &target_id,
                            ],
                        )?;
                        tx.execute(
                            "UPDATE groups SET current_epoch = ?1, updated_at_ms = ?2 WHERE group_id = ?3",
                            params![new_epoch as i64, now_ms as i64, &group_id],
                        )?;
                        tx.execute(
                            "UPDATE conversations SET current_epoch = ?1 WHERE conversation_id = ?2",
                            params![new_epoch as i64, &conv_id],
                        )?;
                        let commit_id = new_opaque_id("cmt");
                        tx.execute(
                            "INSERT INTO epoch_commits (
                                group_id, new_epoch, commit_id, previous_epoch,
                                change_kind, affected_identity_id, committed_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![
                                &group_id,
                                new_epoch as i64,
                                &commit_id,
                                prev_epoch as i64,
                                if is_self_leave {
                                    "member_left"
                                } else {
                                    "member_removed"
                                },
                                &target_id,
                                now_ms as i64,
                            ],
                        )?;

                        // 1) 向变更前所有非群主成员（包括被移除者，使其明确收到 self_removed 切状态）发 MlsCommit
                        let commit_container = CiphertextContainer::MlsCommit {
                            group_id_hint_b64: mls_gid_b64.clone(),
                            epoch: prev_epoch,
                            mls_commit_b64: STANDARD.encode(&commit_bytes),
                        };
                        let commit_blob = serde_json::to_vec(&commit_container)
                            .map_err(|e| CoreError::Codec(e.to_string()))?;
                        for (mem_id, mem_dev) in &existing_members {
                            if mem_dev == &me.device_id {
                                continue;
                            }
                            if let Some(routes) = load_peer_routes(&tx, mem_id, mem_dev, "group")? {
                                enqueue_outbox_for_routes(
                                    &tx,
                                    None,
                                    &conv_id,
                                    "mls_commit",
                                    Some(mem_id),
                                    mem_dev,
                                    &routes,
                                    false,
                                    &commit_blob,
                                    expires_at_ms,
                                    now_ms,
                                )?;
                            }
                        }

                        // 2) 在 new_epoch 下加密 GroupEpochCommit 元数据，仅投递给剩余活跃成员（被移除者无法解密！）
                        let post_members = load_active_group_members(&tx, &group_id)?;
                        if post_members.len() > 1 {
                            let all_member_routes = collect_all_group_member_routes_in_tx(
                                &tx,
                                &group_id,
                                &relays,
                                now_ms,
                                self.allow_insecure_localhost,
                            )?;
                            let meta_env = InnerEnvelope::new(
                                InnerBusinessPayload::GroupEpochCommit(GroupEpochCommitPayload {
                                    group_id: group_id.clone(),
                                    previous_epoch: prev_epoch,
                                    new_epoch,
                                    commit_id,
                                    change_kind,
                                    affected_identity_id: Some(target_id.clone()),
                                    committed_at_ms: now_ms,
                                    mls_commit_b64: STANDARD.encode(&commit_bytes),
                                    mls_welcome_b64: None,
                                    member_routes: all_member_routes,
                                }),
                            );
                            let meta_bytes = serde_json::to_vec(&meta_env)
                                .map_err(|e| CoreError::Codec(e.to_string()))?;
                            let (meta_ct, _) = encrypt_application_message(
                                &tx,
                                &mut mls_group,
                                &bundle,
                                &meta_bytes,
                            )?;
                            let meta_container = CiphertextContainer::MlsApplication {
                                group_id_hint_b64: mls_gid_b64.clone(),
                                mls_message_b64: STANDARD.encode(meta_ct),
                            };
                            let meta_blob = serde_json::to_vec(&meta_container)
                                .map_err(|e| CoreError::Codec(e.to_string()))?;
                            for (mem_id, mem_dev) in &post_members {
                                if mem_dev == &me.device_id {
                                    continue;
                                }
                                if let Some(routes) =
                                    load_peer_routes(&tx, mem_id, mem_dev, "group")?
                                {
                                    enqueue_outbox_for_routes(
                                        &tx,
                                        None,
                                        &conv_id,
                                        "mls_application",
                                        Some(mem_id),
                                        mem_dev,
                                        &routes,
                                        false,
                                        &meta_blob,
                                        expires_at_ms,
                                        now_ms,
                                    )?;
                                }
                            }
                        }

                        mark_draft_membership_changed_if_present(&tx, &conv_id)?;

                        let summary = if is_self_leave {
                            format!("{target_display_name} 已退出群聊")
                        } else {
                            format!("{target_display_name} 已被移出群聊")
                        };
                        let _ = insert_system_event_message(
                            &tx,
                            &conv_id,
                            ConversationKind::Group,
                            new_epoch,
                            &summary,
                            now_ms,
                        )?;
                        tx.execute(
                            "UPDATE pending_group_ops SET state = 'done' WHERE op_seq = ?1",
                            params![op_seq],
                        )?;
                        ev_opt = Some(CoreEvent::GroupMembershipChanged {
                            group_id: group_id.clone(),
                            conversation_id: conv_id.clone(),
                            new_epoch,
                            summary,
                        });
                    }
                }

                tx.commit()?;
            }

            if let Some(ev) = ev_opt {
                self.push_event(ev);
            }
            committed += 1;
        }

        Ok(committed)
    }

    /// 读取群详情视图（含成员列表、仅群主可见待处理邀请、20 人上限统计与退群禁用原因）。
    pub fn get_group_detail(&self, group_id: &str) -> CoreResult<GroupDetailView> {
        let me = load_local_identity(self.db.conn())?;
        let now_ms = self.now_ms();
        let row: Option<(String, String, String, i64, String, i64)> = self
            .db
            .conn()
            .query_row(
                "SELECT conversation_id, group_name, owner_identity_id, current_epoch,
                        local_member_state, needs_reinvite
                 FROM groups WHERE group_id = ?1",
                params![group_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()?;
        let (conv_id, group_name, owner_id, current_epoch, local_state_str, needs_reinvite) =
            row.ok_or_else(|| CoreError::NotFound(format!("群不存在: {group_id}")))?;
        let is_local_owner = owner_id == me.identity_id;
        let local_member_state = str_to_member_state(&local_state_str);

        let mut members = Vec::new();
        {
            let mut stmt = self.db.conn().prepare(
                "SELECT identity_id, device_id, display_name, identity_pubkey_b64,
                        role, state, joined_epoch
                 FROM group_members
                 WHERE group_id = ?1
                 ORDER BY CASE WHEN role = 'owner' THEN 0 ELSE 1 END, joined_epoch ASC, identity_id ASC",
            )?;
            let rows = stmt.query_map(params![group_id], |r| {
                let pub_b64: String = r.get(3)?;
                let safety_fp = decode_ed25519_pubkey(&pub_b64)
                    .ok()
                    .map(|vk| {
                        format_safety_fingerprint(&derive_identity_fingerprint(&vk.to_bytes()))
                    })
                    .unwrap_or_default();
                Ok(GroupMemberView {
                    identity_id: r.get(0)?,
                    device_id: r.get(1)?,
                    display_name: r.get(2)?,
                    safety_fingerprint: safety_fp,
                    role: str_to_member_role(&r.get::<_, String>(4)?),
                    state: str_to_member_state(&r.get::<_, String>(5)?),
                    joined_epoch: r.get::<_, i64>(6)? as u64,
                })
            })?;
            for item in rows {
                members.push(item?);
            }
        }

        let active_member_count = members
            .iter()
            .filter(|m| matches!(m.state, MemberState::Active | MemberState::LeavePending))
            .count();

        let mut pending_invites = Vec::new();
        if is_local_owner {
            let mut stmt = self.db.conn().prepare(
                "SELECT invite_id, peer_identity_id, peer_display_name, peer_pubkey_b64,
                        state, created_at_ms, expires_at_ms
                 FROM invites
                 WHERE group_id = ?1 AND kind = 'group_outgoing' AND state = 'pending' AND expires_at_ms > ?2
                 ORDER BY created_at_ms DESC",
            )?;
            let rows = stmt.query_map(params![group_id, now_ms as i64], |r| {
                let pub_b64: Option<String> = r.get(3)?;
                let safety_fp = pub_b64.as_deref().and_then(|b64| {
                    decode_ed25519_pubkey(b64).ok().map(|vk| {
                        format_safety_fingerprint(&derive_identity_fingerprint(&vk.to_bytes()))
                    })
                });
                Ok(PendingInviteView {
                    invite_id: r.get(0)?,
                    kind: "group_outgoing".into(),
                    group_id: Some(group_id.to_string()),
                    group_name: Some(group_name.clone()),
                    peer_identity_id: r.get(1)?,
                    peer_display_name: r.get(2)?,
                    safety_fingerprint: safety_fp,
                    state: str_to_invite_state(&r.get::<_, String>(4)?),
                    created_at_ms: r.get::<_, i64>(5)? as u64,
                    expires_at_ms: r.get::<_, i64>(6)? as u64,
                })
            })?;
            for item in rows {
                pending_invites.push(item?);
            }
        }

        let active_others = active_member_count.saturating_sub(
            if matches!(
                local_member_state,
                MemberState::Active | MemberState::LeavePending
            ) {
                1
            } else {
                0
            },
        );
        let (can_leave, leave_disabled_reason) = if is_local_owner && active_others > 0 {
            (
                false,
                Some("首版不支持群主在仍有其他成员时退群或转让群主".into()),
            )
        } else if local_member_state != MemberState::Active {
            (false, Some("当前已发起退群或已离开群聊".into()))
        } else {
            (true, None)
        };

        Ok(GroupDetailView {
            group_id: group_id.to_string(),
            conversation_id: conv_id,
            group_name,
            owner_identity_id: owner_id,
            is_local_owner,
            current_epoch: current_epoch as u64,
            local_member_state,
            can_send: local_member_state == MemberState::Active && needs_reinvite == 0,
            can_leave,
            leave_disabled_reason,
            needs_reinvite: needs_reinvite != 0,
            active_member_count,
            pending_invite_count: pending_invites.len(),
            max_members: MAX_GROUP_MEMBERS,
            members,
            pending_invites,
        })
    }
}

// =========================================================================
// 群聊内部辅助函数
// =========================================================================

pub(crate) fn mark_draft_membership_changed_if_present(
    conn: &Connection,
    conversation_id: &str,
) -> CoreResult<()> {
    let has_draft: i64 = conn.query_row(
        "SELECT COUNT(*) FROM drafts WHERE conversation_id = ?1 AND LENGTH(TRIM(body)) > 0",
        params![conversation_id],
        |r| r.get(0),
    )?;
    if has_draft > 0 {
        conn.execute(
            "UPDATE conversations SET membership_change_unconfirmed = 1 WHERE conversation_id = ?1",
            params![conversation_id],
        )?;
    }
    Ok(())
}

fn load_group_member_hints(conn: &Connection, group_id: &str) -> CoreResult<Vec<GroupMemberHint>> {
    let mut stmt = conn.prepare(
        "SELECT identity_id, display_name FROM group_members
         WHERE group_id = ?1 AND state IN ('active', 'leave_pending')
         ORDER BY joined_epoch ASC, identity_id ASC",
    )?;
    let rows = stmt.query_map(params![group_id], |r| {
        Ok(GroupMemberHint {
            identity_id: r.get(0)?,
            display_name: r.get(1)?,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn load_contact_dm(
    conn: &Connection,
    peer_identity_id: &str,
) -> CoreResult<Option<(String, String)>> {
    let row: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT device_id, direct_conversation_id FROM contacts WHERE identity_id = ?1",
            params![peer_identity_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(dev, conv)| conv.map(|c| (dev, c))))
}

pub(crate) fn enqueue_dm_inner_envelope(
    conn: &Connection,
    bundle: &crate::mls::MlsCredentialBundle,
    dm_conv_id: &str,
    peer_identity_id: &str,
    peer_device_id: &str,
    inner: &InnerEnvelope,
    now_ms: u64,
) -> CoreResult<()> {
    let mls_gid_b64: String = conn.query_row(
        "SELECT mls_group_id_b64 FROM conversations WHERE conversation_id = ?1",
        params![dm_conv_id],
        |r| r.get(0),
    )?;
    let gid_bytes = STANDARD
        .decode(&mls_gid_b64)
        .map_err(|e| CoreError::Codec(e.to_string()))?;
    let mut mls_group = load_mls_group(conn, &gid_bytes)?;
    let inner_bytes = serde_json::to_vec(inner).map_err(|e| CoreError::Codec(e.to_string()))?;
    let (mls_ct, _) = encrypt_application_message(conn, &mut mls_group, bundle, &inner_bytes)?;
    let container = CiphertextContainer::MlsApplication {
        group_id_hint_b64: mls_gid_b64,
        mls_message_b64: STANDARD.encode(mls_ct),
    };
    let blob = serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;
    let routes =
        load_peer_routes(conn, peer_identity_id, peer_device_id, "direct")?.ok_or_else(|| {
            CoreError::InvalidState(format!("缺少联系人 {peer_identity_id} 的单聊路由"))
        })?;
    enqueue_outbox_for_routes(
        conn,
        None,
        dm_conv_id,
        "mls_application",
        Some(peer_identity_id),
        peer_device_id,
        &routes,
        false,
        &blob,
        now_ms.saturating_add(MAX_ENVELOPE_TTL_MS),
        now_ms,
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn send_group_invite_over_dm_in_tx(
    conn: &Connection,
    me: &crate::client::LocalIdentityRecord,
    bundle: &crate::mls::MlsCredentialBundle,
    group_id: &str,
    group_name: &str,
    current_epoch: u64,
    member_summary: &[GroupMemberHint],
    peer_id: &str,
    peer_dev: &str,
    peer_name: &str,
    peer_pub_b64: &str,
    dm_conv_id: &str,
    now_ms: u64,
    expires_at_ms: u64,
) -> CoreResult<String> {
    let invite_id = new_opaque_id("ginv");
    let invite_payload = GroupInvitePayload {
        group_id: group_id.to_string(),
        group_name: group_name.to_string(),
        invite_id: invite_id.clone(),
        owner_identity_id: me.identity_id.clone(),
        owner_identity_pubkey_b64: me.pubkey_b64.clone(),
        owner_device_id: me.device_id.clone(),
        invitee_identity_id: peer_id.to_string(),
        current_epoch,
        issued_at_ms: now_ms,
        expires_at_ms,
        member_summary: member_summary.to_vec(),
    };
    let signed = SignedGroupInvite::sign(invite_payload, &me.signing_key)?;
    let signed_json =
        serde_json::to_string(&signed).map_err(|e| CoreError::Codec(e.to_string()))?;

    conn.execute(
        "INSERT INTO invites (
            invite_id, kind, group_id, peer_identity_id, peer_device_id,
            peer_display_name, peer_pubkey_b64, payload_json, state,
            created_at_ms, expires_at_ms, updated_at_ms
         ) VALUES (?1, 'group_outgoing', ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?8)",
        params![
            &invite_id,
            group_id,
            peer_id,
            peer_dev,
            peer_name,
            peer_pub_b64,
            signed_json,
            now_ms as i64,
            expires_at_ms as i64,
        ],
    )?;

    let env = InnerEnvelope::new(InnerBusinessPayload::GroupInvite(signed));
    enqueue_dm_inner_envelope(conn, bundle, dm_conv_id, peer_id, peer_dev, &env, now_ms)?;
    Ok(invite_id)
}

/// 收集群内所有活跃成员（含群主自身）的最新签名群路由与群回执路由，用于附带在 GroupEpochCommit 内。
fn collect_all_group_member_routes_in_tx(
    conn: &Connection,
    group_id: &str,
    self_relays: &[crate::models::LocalRelayConfig],
    now_ms: u64,
    allow_insecure_localhost: bool,
) -> CoreResult<Vec<weiyi_protocol::SignedRelayRouteList>> {
    let me = load_local_identity(conn)?;
    let mut out = Vec::new();
    if !self_relays.is_empty() {
        let my_group = mint_signed_self_routes_in_tx(
            conn,
            self_relays,
            "group",
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            allow_insecure_localhost,
        )?;
        let my_receipt = mint_signed_self_routes_in_tx(
            conn,
            self_relays,
            "group_receipt",
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            allow_insecure_localhost,
        )?;
        out.push(my_group);
        out.push(my_receipt);
    }

    let active = load_active_group_members(conn, group_id)?;
    for (mem_id, mem_dev) in active {
        if mem_id == me.identity_id {
            continue;
        }
        if let Some(gr) = load_peer_routes(conn, &mem_id, &mem_dev, "group")? {
            out.push(gr);
        }
        if let Some(rr) = load_peer_routes(conn, &mem_id, &mem_dev, "group_receipt")? {
            out.push(rr);
        }
    }
    Ok(out)
}

#[allow(dead_code)]
pub(crate) fn _group_role_label(r: MemberRole) -> &'static str {
    member_role_to_str(r)
}
