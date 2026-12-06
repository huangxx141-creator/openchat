//! 首次加友（二维码/口令）、身份指纹核验与联系人管理（拉黑隔离 / 删除联系人）。
//!
//! 关键安全不变量：
//! - 二维码/口令仅接受 `weiyi:v1:invite:` 前缀，严禁打开外部 URL；
//! - 未加友前仅允许向邀请中的临时邀请信箱提交一次确认请求；
//! - 双方确认后建立 **2 设备 OpenMLS 组** 作为单聊会话；
//! - 检测到联系人身份指纹变化时立即暂停自动发送并告警；
//! - 拉黑阻止新私聊，绝不清除对方已存记录，绝不退出共同群。

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use weiyi_protocol::{
    decode_ed25519_pubkey, decrypt_contact_request_sensitive, derive_identity_fingerprint,
    encrypt_contact_accept_sensitive, encrypt_contact_request_sensitive, format_safety_fingerprint,
    CiphertextContainer, ContactInvitePayload, ContactTrustState, ContactVerifyAccept,
    ContactVerifyAcceptSensitive, ContactVerifyRequest, ContactVerifyRequestSensitive,
    ConversationKind, InviteState, RelayEndpointDescriptor, RelayRoutePayload, SignedContactInvite,
    SignedRelayRouteList, MAX_ENVELOPE_TTL_MS, PROTOCOL_VERSION,
};

use crate::client::{
    enqueue_outbox_for_routes, insert_system_event_message, invite_state_to_str,
    load_enabled_relays_from_conn, load_local_identity, load_mls_bundle,
    mint_signed_self_routes_in_tx, new_opaque_id, str_to_invite_state, str_to_trust_state,
    trust_state_to_str, verify_and_store_peer_routes, WeiYiClient,
};
use crate::error::{CoreError, CoreResult};
use crate::mls::{add_members_and_merge, create_mls_group, parse_and_validate_key_package};
use crate::models::{
    ContactInvitePreview, ContactView, CoreEvent, CreatedContactInvite, PendingInviteView,
    TempInviteRelayConfig,
};

/// 默认加友邀请有效期：30 分钟（短时单次使用）。
pub const DEFAULT_CONTACT_INVITE_TTL_SECS: u64 = 30 * 60;

impl WeiYiClient {
    /// 生成短时单次使用的加友二维码/口令（`weiyi:v1:invite:...`）。
    ///
    /// 若传入 `temp_relays`（由自托管驿站签发的临时邀请限额信箱），将严格使用这些临时信箱；
    /// 否则在创建邀请的同一事务中，每座启用驿站只消费一张独立临时授权。
    pub fn create_contact_invite(
        &mut self,
        ttl_secs: Option<u64>,
        temp_relays: Option<Vec<TempInviteRelayConfig>>,
    ) -> CoreResult<CreatedContactInvite> {
        let now_ms = self.now_ms();
        let ttl_ms = ttl_secs
            .unwrap_or(DEFAULT_CONTACT_INVITE_TTL_SECS)
            .clamp(60, 7 * 24 * 3600)
            * 1000;
        let mut expires_at_ms = now_ms.saturating_add(ttl_ms);
        let invite_id = new_opaque_id("inv");

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;

        let chosen_relays: Vec<TempInviteRelayConfig> = match temp_relays {
            Some(list) if !list.is_empty() => list,
            _ => {
                let mut list = Vec::new();
                tx.execute(
                    "DELETE FROM invite_grants WHERE expires_at_ms <= ?1",
                    [now_ms as i64],
                )?;
                for relay in load_enabled_relays_from_conn(&tx)? {
                    let (raw, until): (String,u64) = tx.query_row(
                        "SELECT grant_json,expires_at_ms FROM invite_grants
                         WHERE relay_id=?1 AND base_url=?2 AND grant_json IS NOT NULL AND expires_at_ms>?3
                         ORDER BY expires_at_ms,rowid LIMIT 1", params![relay.relay_id,relay.base_url,now_ms],
                        |row| Ok((row.get(0)?,row.get(1)?))
                    ).optional()?.ok_or_else(||CoreError::InvalidState("此驿站的单次邀请名额已用完或过期，请导入新的节点授权".into()))?;
                    let grant: TempInviteRelayConfig =
                        serde_json::from_str(&raw).map_err(|e| CoreError::Codec(e.to_string()))?;
                    expires_at_ms = expires_at_ms.min(until);
                    // Retain the spent mailbox identifier until expiry: re-import must not refill it.
                    tx.execute("UPDATE invite_grants SET grant_json=NULL WHERE relay_id=?1 AND mailbox_handle=?2",params![grant.relay_id,grant.mailbox_handle])?;
                    list.push(grant);
                }
                if list.is_empty() {
                    return Err(CoreError::InvalidState(
                        "请先导入自托管驿站的设备授权".into(),
                    ));
                }
                list
            }
        };

        let mut descriptors = Vec::with_capacity(chosen_relays.len());
        let mut relay_summary = Vec::with_capacity(chosen_relays.len());
        let permanent_relays = load_enabled_relays_from_conn(&tx)?;
        for (idx, tr) in chosen_relays.iter().enumerate() {
            use weiyi_protocol::{CapabilityScope, WriteGrantKind};
            if !permanent_relays.iter().any(|r| {
                r.relay_id == tr.relay_id
                    && r.base_url == tr.base_url
                    && r.mailbox_handle != tr.mailbox_handle
            }) {
                return Err(CoreError::InvalidState(
                    "临时信箱必须独立于已启用节点的永久信箱".into(),
                ));
            }
            let check = |token: &str| {
                super::provision::inspect(
                    token,
                    &tr.relay_id,
                    &tr.mailbox_handle,
                    &me.device_id,
                    now_ms,
                )
            };
            let (read, ack, write) = (
                check(&tr.read_token)?,
                check(&tr.ack_token)?,
                check(&tr.write_token)?,
            );
            if read.scope != CapabilityScope::Read
                || ack.scope != CapabilityScope::Ack
                || !matches!(
                    write.scope,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::TempInvite { .. }
                    }
                )
            {
                return Err(CoreError::InvalidState(
                    "公开邀请只允许使用临时邀请写权限".into(),
                ));
            }
            expires_at_ms = expires_at_ms
                .min(read.expires_at_ms)
                .min(ack.expires_at_ms)
                .min(write.expires_at_ms);
            descriptors.push(RelayEndpointDescriptor {
                relay_id: tr.relay_id.clone(),
                base_url: tr.base_url.clone(),
                mailbox_handle: tr.mailbox_handle.clone(),
                write_token: tr.write_token.clone(),
                priority: idx as u8,
            });
            relay_summary.push(tr.base_url.clone());

            // 仅将与主收件信箱不同的临时信箱或第一个临时信箱登记至 temp_invite_mailboxes 以支持拉取与单次消费校验
            tx.execute(
                "INSERT OR REPLACE INTO temp_invite_mailboxes (
                    invite_id, relay_id, base_url, mailbox_handle,
                    read_token, write_token, ack_token, expires_at_ms, consumed
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
                params![
                    &invite_id,
                    &tr.relay_id,
                    &tr.base_url,
                    &tr.mailbox_handle,
                    &tr.read_token,
                    &tr.write_token,
                    &tr.ack_token,
                    expires_at_ms as i64,
                ],
            )?;
        }

        tx.execute(
            "UPDATE temp_invite_mailboxes SET expires_at_ms=?1 WHERE invite_id=?2",
            params![expires_at_ms as i64, &invite_id],
        )?;
        let route_payload = RelayRoutePayload {
            version: PROTOCOL_VERSION,
            owner_identity_pubkey_b64: me.pubkey_b64.clone(),
            owner_device_id: me.device_id.clone(),
            route_version: me.route_version.max(1),
            issued_at_ms: now_ms,
            expires_at_ms,
            relays: descriptors,
        };
        let signed_routes = SignedRelayRouteList::sign(
            route_payload,
            &me.signing_key,
            self.allow_insecure_localhost,
        )?;

        let invite_payload = ContactInvitePayload {
            version: PROTOCOL_VERSION,
            invite_id: invite_id.clone(),
            inviter_display_name: me.display_name.clone(),
            inviter_identity_pubkey_b64: me.pubkey_b64.clone(),
            inviter_hpke_pubkey_b64: me.contact_hpke_pubkey_b64.clone(),
            inviter_device_id: me.device_id.clone(),
            identity_fingerprint: me.fingerprint.clone(),
            issued_at_ms: now_ms,
            expires_at_ms,
            temp_inbox_routes: signed_routes,
        };
        let signed_invite = SignedContactInvite::sign(
            invite_payload,
            &me.signing_key,
            self.allow_insecure_localhost,
        )?;
        let invite_code = signed_invite.encode_invite_code()?;
        let payload_json =
            serde_json::to_string(&signed_invite).map_err(|e| CoreError::Codec(e.to_string()))?;

        tx.execute(
            "INSERT INTO invites (
                invite_id, kind, group_id, peer_identity_id, peer_device_id,
                peer_display_name, peer_pubkey_b64, payload_json, state,
                created_at_ms, expires_at_ms, updated_at_ms
             ) VALUES (?1, 'contact_outgoing_code', NULL, NULL, NULL, NULL, NULL, ?2, 'pending', ?3, ?4, ?3)",
            params![
                &invite_id,
                payload_json,
                now_ms as i64,
                expires_at_ms as i64,
            ],
        )?;
        tx.commit()?;

        Ok(CreatedContactInvite {
            invite_id,
            invite_code,
            safety_fingerprint: format_safety_fingerprint(&me.fingerprint),
            relay_summary,
            expires_at_ms,
        })
    }

    /// 离线/在线解码并验签加友口令，生成名片确认预览（严禁打开外部 URL）。
    pub fn preview_contact_invite(&self, invite_code: &str) -> CoreResult<ContactInvitePreview> {
        let signed = SignedContactInvite::decode_and_verify_signature(
            invite_code,
            self.allow_insecure_localhost,
        )?;
        let now_ms = self.now_ms();
        let inviter_vk = decode_ed25519_pubkey(&signed.payload.inviter_identity_pubkey_b64)?;
        let fp = derive_identity_fingerprint(&inviter_vk.to_bytes());
        let inviter_identity_id = format!("id_{}", &fp[..24]);

        let existing_invite_state: Option<String> = self
            .db
            .conn()
            .query_row(
                "SELECT state FROM invites WHERE invite_id = ?1",
                params![&signed.payload.invite_id],
                |r| r.get(0),
            )
            .optional()?;
        let already_consumed = existing_invite_state
            .as_deref()
            .is_some_and(|s| s != "pending");

        let existing_contact: Option<(String, String)> = self
            .db
            .conn()
            .query_row(
                "SELECT identity_fingerprint, device_id FROM contacts WHERE identity_id = ?1",
                params![&inviter_identity_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (already_contact, fingerprint_changed) = match existing_contact {
            Some((old_fp, _)) => (true, old_fp != fp),
            None => (false, false),
        };

        Ok(ContactInvitePreview {
            invite_id: signed.payload.invite_id,
            inviter_display_name: signed.payload.inviter_display_name,
            inviter_identity_id,
            inviter_device_id: signed.payload.inviter_device_id,
            identity_fingerprint: fp.clone(),
            safety_fingerprint: format_safety_fingerprint(&fp),
            relay_urls: signed
                .payload
                .temp_inbox_routes
                .payload
                .relays
                .iter()
                .map(|r| r.base_url.clone())
                .collect(),
            expires_at_ms: signed.payload.expires_at_ms,
            is_expired: now_ms >= signed.payload.expires_at_ms,
            already_consumed,
            already_contact,
            fingerprint_changed,
        })
    }

    /// 扫描/输入邀请口令并在名片页确认“添加联系人”：
    /// 仅向邀请中的临时信箱提交一次加友确认请求（携带我方 KeyPackage 与签名永久收件节点路由）。
    pub fn send_contact_request(&mut self, invite_code: &str) -> CoreResult<PendingInviteView> {
        let now_ms = self.now_ms();
        let signed = SignedContactInvite::decode_unexpired_checked(
            invite_code,
            now_ms,
            self.allow_insecure_localhost,
        )?;
        let inviter_vk = decode_ed25519_pubkey(&signed.payload.inviter_identity_pubkey_b64)?;
        let inviter_fp = derive_identity_fingerprint(&inviter_vk.to_bytes());
        let inviter_identity_id = format!("id_{}", &inviter_fp[..24]);

        let relays = self.load_enabled_relays()?;
        if relays.is_empty() {
            return Err(CoreError::InvalidState(
                "发送加友请求前请先配置至少一个本机收件驿站".into(),
            ));
        }

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        if inviter_identity_id == me.identity_id {
            return Err(CoreError::InvalidState("不能添加自己为联系人".into()));
        }

        // 防重复扫描/重用同一邀请 ID
        let dup_invite: Option<String> = tx
            .query_row(
                "SELECT state FROM invites WHERE invite_id = ?1",
                params![&signed.payload.invite_id],
                |r| r.get(0),
            )
            .optional()?;
        if dup_invite.is_some() {
            return Err(CoreError::InvalidInviteOrRoute(
                "该加友邀请已使用，请建议对方刷新新的邀请二维码或口令".into(),
            ));
        }

        // 若对方已存在且公钥/指纹发生变更，立即暂停自动发送并标记告警
        let existing_fp: Option<String> = tx
            .query_row(
                "SELECT identity_fingerprint FROM contacts WHERE device_id = ?1 OR identity_id = ?2",
                params![&signed.payload.inviter_device_id, &inviter_identity_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old_fp) = existing_fp {
            if old_fp != inviter_fp {
                tx.execute(
                    "UPDATE contacts
                     SET trust_state = 'identity_changed',
                         pending_new_pubkey_b64 = ?1,
                         pending_new_fingerprint = ?2,
                         updated_at_ms = ?3
                     WHERE identity_id = ?4 OR device_id = ?5",
                    params![
                        &signed.payload.inviter_identity_pubkey_b64,
                        &inviter_fp,
                        now_ms as i64,
                        &inviter_identity_id,
                        &signed.payload.inviter_device_id,
                    ],
                )?;
                tx.commit()?;
                self.push_event(CoreEvent::IdentityFingerprintChanged {
                    identity_id: inviter_identity_id.clone(),
                    display_name: signed.payload.inviter_display_name.clone(),
                    new_safety_fingerprint: format_safety_fingerprint(&inviter_fp),
                });
                return Err(CoreError::IdentityChanged(format!(
                    "联系人 {} 的身份指纹发生变化，请核验后重试",
                    signed.payload.inviter_display_name
                )));
            }
        }

        let bundle = load_mls_bundle(&tx, &me)?;
        let kp_bytes = bundle.generate_key_package_bytes(&tx)?;
        let my_routes = mint_signed_self_routes_in_tx(
            &tx,
            &relays,
            "direct",
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;

        let mut req = ContactVerifyRequest {
            invite_id: signed.payload.invite_id.clone(),
            requester_identity_pubkey_b64: me.pubkey_b64.clone(),
            requester_device_id: me.device_id.clone(),
            requester_hpke_pubkey_b64: me.contact_hpke_pubkey_b64.clone(),
            encrypted_payload_b64: encrypt_contact_request_sensitive(
                &signed.payload.inviter_hpke_pubkey_b64,
                &signed.payload.invite_id,
                &ContactVerifyRequestSensitive {
                    requester_display_name: me.display_name.clone(),
                    key_package_b64: STANDARD.encode(kp_bytes),
                    relay_routes: my_routes,
                },
            )?,
            requested_at_ms: now_ms,
            signature_b64: String::new(),
        };
        req.sign_in_place(&me.signing_key)?;

        let container = CiphertextContainer::ContactVerifyRequest(req);
        let blob = serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;

        // 严格记录发出的加友邀请（保存原邀请人公钥供后续验证 ContactVerifyAccept 防冒充）
        let invite_record_json =
            serde_json::to_string(&signed).map_err(|e| CoreError::Codec(e.to_string()))?;
        tx.execute(
            "INSERT INTO invites (
                invite_id, kind, group_id, peer_identity_id, peer_device_id,
                peer_display_name, peer_pubkey_b64, payload_json, state,
                created_at_ms, expires_at_ms, updated_at_ms
             ) VALUES (?1, 'contact_outgoing', NULL, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?7)",
            params![
                &signed.payload.invite_id,
                &inviter_identity_id,
                &signed.payload.inviter_device_id,
                &signed.payload.inviter_display_name,
                &signed.payload.inviter_identity_pubkey_b64,
                invite_record_json,
                now_ms as i64,
                signed.payload.expires_at_ms as i64,
            ],
        )?;

        // 仅投递至邀请内签名的临时邀请信箱路由（固定有效期不超过邀请到期且不超过 7 天）
        let env_exp = signed
            .payload
            .expires_at_ms
            .min(now_ms.saturating_add(MAX_ENVELOPE_TTL_MS));
        enqueue_outbox_for_routes(
            &tx,
            None,
            &format!("invite:{}", signed.payload.invite_id),
            "contact_verify_request",
            Some(&inviter_identity_id),
            &signed.payload.inviter_device_id,
            &signed.payload.temp_inbox_routes,
            false,
            &blob,
            env_exp,
            now_ms,
        )?;
        tx.commit()?;

        self.push_event(CoreEvent::InviteUpdated {
            invite_id: signed.payload.invite_id.clone(),
            kind: "contact_outgoing".into(),
            state: InviteState::Pending,
        });

        Ok(PendingInviteView {
            invite_id: signed.payload.invite_id,
            kind: "contact_outgoing".into(),
            group_id: None,
            group_name: None,
            peer_identity_id: Some(inviter_identity_id),
            peer_display_name: Some(signed.payload.inviter_display_name),
            safety_fingerprint: Some(format_safety_fingerprint(&inviter_fp)),
            state: InviteState::Pending,
            created_at_ms: now_ms,
            expires_at_ms: signed.payload.expires_at_ms,
        })
    }

    /// 邀请人确认通过一条收到的加友请求：
    /// 建立 2 个设备成员的 OpenMLS 组作为单聊会话，并发回带 Welcome 与签名永久路由的 `ContactVerifyAccept`。
    pub fn accept_contact_request(&mut self, invite_id: &str) -> CoreResult<ContactView> {
        let now_ms = self.now_ms();
        let relays = self.load_enabled_relays()?;
        if relays.is_empty() {
            return Err(CoreError::InvalidState(
                "确认加友前请先配置至少一个本机收件驿站".into(),
            ));
        }

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        let row: Option<(String, String, i64)> = tx
            .query_row(
                "SELECT payload_json, state, expires_at_ms FROM invites
                 WHERE invite_id = ?1 AND kind = 'contact_incoming'",
                params![invite_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (payload_json, state_str, expires_at_ms) =
            row.ok_or_else(|| CoreError::NotFound(format!("未找到待处理加友请求: {invite_id}")))?;
        if str_to_invite_state(&state_str) != InviteState::Pending {
            return Err(CoreError::InvalidState(
                "该加友请求已处理，不可重复确认".into(),
            ));
        }
        if now_ms >= expires_at_ms as u64 {
            tx.execute(
                "UPDATE invites SET state = 'expired', updated_at_ms = ?1 WHERE invite_id = ?2",
                params![now_ms as i64, invite_id],
            )?;
            tx.commit()?;
            return Err(CoreError::InvalidInviteOrRoute("该加友邀请已过期".into()));
        }

        let req: ContactVerifyRequest =
            serde_json::from_str(&payload_json).map_err(|e| CoreError::Codec(e.to_string()))?;
        req.verify(now_ms, self.allow_insecure_localhost)?;
        let sensitive = decrypt_contact_request_sensitive(&me.contact_hpke_secret, &req)?;

        let peer_vk = decode_ed25519_pubkey(&req.requester_identity_pubkey_b64)?;
        let peer_pubkey = peer_vk.to_bytes();
        let peer_fp = derive_identity_fingerprint(&peer_pubkey);
        let peer_identity_id = format!("id_{}", &peer_fp[..24]);

        // 解析并校验对方的 OpenMLS KeyPackage
        sensitive
            .relay_routes
            .verify(&peer_pubkey, 0, now_ms, self.allow_insecure_localhost)?;
        let kp_bytes = STANDARD
            .decode(&sensitive.key_package_b64)
            .map_err(|e| CoreError::Codec(format!("KeyPackage Base64 解码失败: {e}")))?;
        let peer_kp = parse_and_validate_key_package(&tx, &kp_bytes)?;

        // 创建双设备 OpenMLS 组作为单聊会话（与群聊共享同一套 MLS 内核）
        let conv_id = new_opaque_id("conv_dm");
        let mls_group_id_bytes = conv_id.as_bytes();
        let mls_group_id_b64 = STANDARD.encode(mls_group_id_bytes);
        let mut mls_group = create_mls_group(&tx, &bundle, mls_group_id_bytes)?;
        let (_commit_bytes, welcome_bytes, new_epoch) =
            add_members_and_merge(&tx, &mut mls_group, &bundle, &[peer_kp])?;

        // 缓存对方经签名的永久收件路由
        verify_and_store_peer_routes(
            &tx,
            &peer_identity_id,
            &peer_pubkey,
            "direct",
            &sensitive.relay_routes,
            now_ms,
            self.allow_insecure_localhost,
        )?;

        // 写入单聊会话与联系人记录
        tx.execute(
            "INSERT INTO conversations (
                conversation_id, kind, title, peer_identity_id, group_id,
                mls_group_id_b64, current_epoch, unread_count,
                last_message_preview, last_sender_name, last_activity_ms, created_at_ms
             ) VALUES (?1, 'direct', ?2, ?3, NULL, ?4, ?5, 0, '', '', ?6, ?6)",
            params![
                &conv_id,
                &sensitive.requester_display_name,
                &peer_identity_id,
                &mls_group_id_b64,
                new_epoch as i64,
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
                identity_pubkey_b64 = excluded.identity_pubkey_b64,
                identity_fingerprint = excluded.identity_fingerprint,
                trust_state = 'verified',
                pending_new_pubkey_b64 = NULL,
                pending_new_fingerprint = NULL,
                direct_conversation_id = excluded.direct_conversation_id,
                updated_at_ms = excluded.updated_at_ms",
            params![
                &peer_identity_id,
                &req.requester_device_id,
                &sensitive.requester_display_name,
                &req.requester_identity_pubkey_b64,
                &peer_fp,
                &conv_id,
                now_ms as i64,
            ],
        )?;

        // 签发我方永久收件路由与 ContactVerifyAccept，写入 Outbox 发回对方
        let my_routes = mint_signed_self_routes_in_tx(
            &tx,
            &relays,
            "direct",
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;
        let mut accept = ContactVerifyAccept {
            invite_id: req.invite_id.clone(),
            conversation_id: conv_id.clone(),
            accepter_identity_pubkey_b64: me.pubkey_b64.clone(),
            accepter_device_id: me.device_id.clone(),
            encrypted_payload_b64: encrypt_contact_accept_sensitive(
                &req.requester_hpke_pubkey_b64,
                &req.invite_id,
                &ContactVerifyAcceptSensitive {
                    accepter_display_name: me.display_name.clone(),
                    mls_welcome_b64: STANDARD.encode(welcome_bytes),
                    ratchet_tree_b64: None,
                    relay_routes: my_routes,
                },
            )?,
            accepted_at_ms: now_ms,
            signature_b64: String::new(),
        };
        accept.sign_in_place(&me.signing_key)?;
        let container = CiphertextContainer::ContactVerifyAccept(accept);
        let blob = serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;

        enqueue_outbox_for_routes(
            &tx,
            None,
            &conv_id,
            "contact_verify_accept",
            Some(&peer_identity_id),
            &req.requester_device_id,
            &sensitive.relay_routes,
            false,
            &blob,
            now_ms.saturating_add(MAX_ENVELOPE_TTL_MS),
            now_ms,
        )?;

        // 标记该邀请及原单次邀请码均已消费
        tx.execute(
            "UPDATE invites SET state = 'accepted', updated_at_ms = ?1 WHERE invite_id = ?2",
            params![now_ms as i64, invite_id],
        )?;
        tx.execute(
            "UPDATE invites SET state = 'accepted', updated_at_ms = ?1 WHERE invite_id = ?2",
            params![now_ms as i64, &req.invite_id],
        )?;
        tx.execute(
            "UPDATE temp_invite_mailboxes SET consumed = 1 WHERE invite_id = ?1",
            params![&req.invite_id],
        )?;

        let _ = insert_system_event_message(
            &tx,
            &conv_id,
            ConversationKind::Direct,
            new_epoch,
            &format!(
                "已与 {} 完成安全核验并建立加密会话",
                sensitive.requester_display_name
            ),
            now_ms,
        )?;

        tx.commit()?;

        self.push_event(CoreEvent::InviteUpdated {
            invite_id: invite_id.to_string(),
            kind: "contact_incoming".into(),
            state: InviteState::Accepted,
        });

        self.get_contact(&peer_identity_id)?
            .ok_or_else(|| CoreError::NotFound(peer_identity_id))
    }

    /// 拒绝收到的加友请求。
    pub fn reject_contact_request(&mut self, invite_id: &str) -> CoreResult<()> {
        let now_ms = self.now_ms();
        let affected = self.db.conn().execute(
            "UPDATE invites SET state = 'rejected', updated_at_ms = ?1
             WHERE invite_id = ?2 AND kind = 'contact_incoming' AND state = 'pending'",
            params![now_ms as i64, invite_id],
        )?;
        if affected == 0 {
            return Err(CoreError::NotFound(format!(
                "未找到待处理加友请求: {invite_id}"
            )));
        }
        self.push_event(CoreEvent::InviteUpdated {
            invite_id: invite_id.to_string(),
            kind: "contact_incoming".into(),
            state: InviteState::Rejected,
        });
        Ok(())
    }

    /// 列出全部联系人（含已验证、身份变更告警与已拉黑状态）。
    pub fn list_contacts(&self) -> CoreResult<Vec<ContactView>> {
        let mut stmt = self.db.conn().prepare(
            "SELECT identity_id, device_id, display_name, identity_pubkey_b64,
                    identity_fingerprint, trust_state, pending_new_fingerprint,
                    direct_conversation_id, created_at_ms
             FROM contacts
             ORDER BY display_name ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let fp: String = r.get(4)?;
            let pending_fp: Option<String> = r.get(6)?;
            Ok(ContactView {
                identity_id: r.get(0)?,
                device_id: r.get(1)?,
                display_name: r.get(2)?,
                identity_pubkey_b64: r.get(3)?,
                safety_fingerprint: format_safety_fingerprint(&fp),
                identity_fingerprint: fp,
                trust_state: str_to_trust_state(&r.get::<_, String>(5)?),
                pending_new_safety_fingerprint: pending_fp
                    .as_deref()
                    .map(format_safety_fingerprint),
                direct_conversation_id: r.get(7)?,
                created_at_ms: r.get::<_, i64>(8)? as u64,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// 按 `identity_id` 查询单个联系人。
    pub fn get_contact(&self, identity_id: &str) -> CoreResult<Option<ContactView>> {
        self.db
            .conn()
            .query_row(
                "SELECT identity_id, device_id, display_name, identity_pubkey_b64,
                        identity_fingerprint, trust_state, pending_new_fingerprint,
                        direct_conversation_id, created_at_ms
                 FROM contacts WHERE identity_id = ?1",
                params![identity_id],
                |r| {
                    let fp: String = r.get(4)?;
                    let pending_fp: Option<String> = r.get(6)?;
                    Ok(ContactView {
                        identity_id: r.get(0)?,
                        device_id: r.get(1)?,
                        display_name: r.get(2)?,
                        identity_pubkey_b64: r.get(3)?,
                        safety_fingerprint: format_safety_fingerprint(&fp),
                        identity_fingerprint: fp,
                        trust_state: str_to_trust_state(&r.get::<_, String>(5)?),
                        pending_new_safety_fingerprint: pending_fp
                            .as_deref()
                            .map(format_safety_fingerprint),
                        direct_conversation_id: r.get(7)?,
                        created_at_ms: r.get::<_, i64>(8)? as u64,
                    })
                },
            )
            .optional()
            .map_err(CoreError::Db)
    }

    /// 列出全部待处理加友请求与待处理入群邀请（联系人页单列展示）。
    pub fn list_pending_invites(&self) -> CoreResult<Vec<PendingInviteView>> {
        let mut stmt = self.db.conn().prepare(
            "SELECT invite_id, kind, group_id, peer_identity_id, peer_display_name,
                    peer_pubkey_b64, payload_json, state, created_at_ms, expires_at_ms
             FROM invites
             WHERE kind IN ('contact_incoming', 'contact_outgoing', 'group_incoming', 'group_outgoing')
               AND state = 'pending'
             ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let kind: String = r.get(1)?;
            let group_id: Option<String> = r.get(2)?;
            let peer_pubkey_b64: Option<String> = r.get(5)?;
            let payload_json: String = r.get(6)?;
            let safety_fp = peer_pubkey_b64.as_deref().and_then(|b64| {
                decode_ed25519_pubkey(b64).ok().map(|vk| {
                    format_safety_fingerprint(&derive_identity_fingerprint(&vk.to_bytes()))
                })
            });
            let group_name = if kind.starts_with("group_") {
                serde_json::from_str::<serde_json::Value>(&payload_json)
                    .ok()
                    .and_then(|v| {
                        v.get("payload")
                            .and_then(|p| p.get("group_name"))
                            .or_else(|| v.get("group_name"))
                            .and_then(|s| s.as_str())
                            .map(|s| s.to_string())
                    })
            } else {
                None
            };
            Ok(PendingInviteView {
                invite_id: r.get(0)?,
                kind,
                group_id,
                group_name,
                peer_identity_id: r.get(3)?,
                peer_display_name: r.get(4)?,
                safety_fingerprint: safety_fp,
                state: str_to_invite_state(&r.get::<_, String>(7)?),
                created_at_ms: r.get::<_, i64>(8)? as u64,
                expires_at_ms: r.get::<_, i64>(9)? as u64,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    /// 检测到联系人设备公钥或身份指纹变更时记录告警并暂停自动发送（供入站校验与 T07 身份变更验证调用）。
    pub fn flag_contact_identity_changed(
        &mut self,
        identity_id: &str,
        new_pubkey_b64: &str,
    ) -> CoreResult<ContactView> {
        let vk = decode_ed25519_pubkey(new_pubkey_b64)?;
        let new_fp = derive_identity_fingerprint(&vk.to_bytes());
        let now_ms = self.now_ms();
        let display_name: String = self
            .db
            .conn()
            .query_row(
                "SELECT display_name FROM contacts WHERE identity_id = ?1",
                params![identity_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| CoreError::NotFound(format!("联系人不存在: {identity_id}")))?;

        self.db.conn().execute(
            "UPDATE contacts
             SET trust_state = 'identity_changed',
                 pending_new_pubkey_b64 = ?1,
                 pending_new_fingerprint = ?2,
                 updated_at_ms = ?3
             WHERE identity_id = ?4",
            params![new_pubkey_b64, &new_fp, now_ms as i64, identity_id],
        )?;

        self.push_event(CoreEvent::IdentityFingerprintChanged {
            identity_id: identity_id.to_string(),
            display_name,
            new_safety_fingerprint: format_safety_fingerprint(&new_fp),
        });

        self.get_contact(identity_id)?
            .ok_or_else(|| CoreError::NotFound(identity_id.to_string()))
    }

    /// 人工核对新安全指纹后重新确认联系人身份，解除发送暂停。
    pub fn verify_contact_fingerprint(
        &mut self,
        identity_id: &str,
        expected_fingerprint_or_safety_code: &str,
    ) -> CoreResult<ContactView> {
        let now_ms = self.now_ms();
        let row: Option<(String, String, Option<String>, Option<String>)> = self
            .db
            .conn()
            .query_row(
                "SELECT identity_pubkey_b64, identity_fingerprint,
                        pending_new_pubkey_b64, pending_new_fingerprint
                 FROM contacts WHERE identity_id = ?1",
                params![identity_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let (cur_pub, cur_fp, pending_pub, pending_fp) =
            row.ok_or_else(|| CoreError::NotFound(format!("联系人不存在: {identity_id}")))?;

        let target_fp = pending_fp.unwrap_or(cur_fp);
        let target_pub = pending_pub.unwrap_or(cur_pub);
        let target_safety = format_safety_fingerprint(&target_fp);
        let input_norm = expected_fingerprint_or_safety_code.trim();
        if !input_norm.eq_ignore_ascii_case(&target_fp)
            && !input_norm.eq_ignore_ascii_case(&target_safety)
        {
            return Err(CoreError::InvalidInviteOrRoute(
                "输入的安全指纹与待核验指纹不一致，已保持暂停发送".into(),
            ));
        }

        self.db.conn().execute(
            "UPDATE contacts
             SET identity_pubkey_b64 = ?1,
                 identity_fingerprint = ?2,
                 trust_state = 'verified',
                 pending_new_pubkey_b64 = NULL,
                 pending_new_fingerprint = NULL,
                 updated_at_ms = ?3
             WHERE identity_id = ?4",
            params![target_pub, target_fp, now_ms as i64, identity_id],
        )?;

        self.get_contact(identity_id)?
            .ok_or_else(|| CoreError::NotFound(identity_id.to_string()))
    }

    /// 拉黑联系人：阻止新私聊，但绝不删除对方已存记录，绝不退出共同群。
    pub fn block_contact(&mut self, identity_id: &str) -> CoreResult<ContactView> {
        let now_ms = self.now_ms();
        let affected = self.db.conn().execute(
            "UPDATE contacts SET trust_state = ?1, updated_at_ms = ?2 WHERE identity_id = ?3",
            params![
                trust_state_to_str(ContactTrustState::Blocked),
                now_ms as i64,
                identity_id,
            ],
        )?;
        if affected == 0 {
            return Err(CoreError::NotFound(format!("联系人不存在: {identity_id}")));
        }
        self.get_contact(identity_id)?
            .ok_or_else(|| CoreError::NotFound(identity_id.to_string()))
    }

    /// 解除拉黑联系人。
    pub fn unblock_contact(&mut self, identity_id: &str) -> CoreResult<ContactView> {
        let now_ms = self.now_ms();
        let affected = self.db.conn().execute(
            "UPDATE contacts SET trust_state = ?1, updated_at_ms = ?2
             WHERE identity_id = ?3 AND trust_state = 'blocked'",
            params![
                trust_state_to_str(ContactTrustState::Verified),
                now_ms as i64,
                identity_id,
            ],
        )?;
        if affected == 0 {
            return Err(CoreError::NotFound(format!(
                "未找到已拉黑联系人: {identity_id}"
            )));
        }
        self.get_contact(identity_id)?
            .ok_or_else(|| CoreError::NotFound(identity_id.to_string()))
    }

    /// 删除联系人及本机单聊会话（仅删除本机记录，绝不影响共同群，也绝不删除对方设备记录）。
    pub fn delete_contact(&mut self, identity_id: &str) -> CoreResult<()> {
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let conv_id: Option<String> = tx
            .query_row(
                "SELECT direct_conversation_id FROM contacts WHERE identity_id = ?1",
                params![identity_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let affected = tx.execute(
            "DELETE FROM contacts WHERE identity_id = ?1",
            params![identity_id],
        )?;
        if affected == 0 {
            return Err(CoreError::NotFound(format!("联系人不存在: {identity_id}")));
        }
        if let Some(cid) = conv_id {
            tx.execute(
                "DELETE FROM drafts WHERE conversation_id = ?1",
                params![&cid],
            )?;
            tx.execute(
                "DELETE FROM messages WHERE conversation_id = ?1",
                params![&cid],
            )?;
            tx.execute(
                "DELETE FROM conversations WHERE conversation_id = ?1",
                params![&cid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// 邀请状态字符串辅助，保留供内部引用。
#[allow(dead_code)]
pub(crate) fn _contact_invite_state_label(s: InviteState) -> &'static str {
    invite_state_to_str(s)
}
