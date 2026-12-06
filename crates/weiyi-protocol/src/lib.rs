//! OpenChat 共享协议契约层 (`weiyi-protocol`)。
//!
//! 本 crate 作为 `weiyi-relay`（独立驿站进程）与 `weiyi-core`（客户端领域核心）的唯一协议契约来源：
//! - [`constants`]：协议版本、7 天固定到期边界、20 人群上限与路径常量；
//! - [`error`]：冻结的结构化 `ErrorCode`、HTTP 状态码映射与脱敏 `ApiErrorResponse`；
//! - [`wire`]：`/v1/envelopes`、`/v1/inbox`、`/v1/receipts`、`/v1/health` 全部 Wire DTO 与时钟/到期校验；
//! - [`capability`]：读/写（联系/群/群回执/临时邀请限额）/清理三权分离能力令牌、密钥轮换、撤销表与副本 `ack_token` 绑定；
//! - [`identity`]：本地 Ed25519 身份指纹、单调递增防回滚签名节点路由与单次加友口令；
//! - [`model`]：共享领域模型、单调投递状态机、20 人上限检查与发送时冻结 `RecipientSnapshot`；
//! - [`e2e`]：仅存在于端到端密文内部的业务负载信封；
//! - [`samples`]：与 `docs/api-contract.md` 同步的规范 JSON 样本。

pub mod capability;
pub mod constants;
pub mod contact_crypto;
pub mod e2e;
pub mod error;
pub mod identity;
pub mod model;
pub mod provision;
pub mod samples;
pub mod wire;

pub use ed25519_dalek;

pub use capability::{
    CapabilityClaims, CapabilityKeyRing, CapabilityScope, EmptyRevocationLookup,
    InMemoryRevocationStore, RelaySigningKey, RevocationEntry, RevocationLookup, RevocationReason,
    TokenRotationNotice, WriteGrantKind, mint_replica_ack_token, parse_bearer_token,
    require_ack_scope, require_read_scope, require_write_scope, sign_capability_token,
    verify_capability_token, verify_replica_ack_token,
};
pub use constants::*;
pub use contact_crypto::{
    ContactVerifyAcceptSensitive, ContactVerifyRequestSensitive, decrypt_contact_accept_sensitive,
    decrypt_contact_request_sensitive, encrypt_contact_accept_sensitive,
    encrypt_contact_request_sensitive, generate_contact_encryption_keypair,
};
pub use e2e::{
    CiphertextContainer, ContactVerifyAccept, ContactVerifyRequest, E2eDeliveryReceipt,
    GroupChangeKind, GroupEpochCommitPayload, GroupInviteAcceptPayload, GroupInviteCancelPayload,
    GroupInvitePayload, GroupInviteRejectPayload, GroupLeaveRequestPayload, GroupMemberHint,
    InnerBusinessPayload, InnerEnvelope, RelayRouteUpdatePayload, RouteUpdateScope,
    SignedGroupInvite, TextMessagePayload,
};
pub use error::{ApiErrorResponse, ErrorCode, ProtocolError};
pub use identity::{
    ContactInvitePayload, RelayEndpointDescriptor, RelayRoutePayload, SignedContactInvite,
    SignedRelayRouteList, decode_ed25519_pubkey, derive_identity_fingerprint,
    format_safety_fingerprint, validate_relay_base_url,
};
pub use model::{
    ContactTrustState, ConversationKind, InviteState, MemberRole, MemberState,
    MessageDeliveryState, RecipientSnapshot, RecipientSnapshotEntry, ReplicaDeliveryState,
    check_group_capacity,
};
pub use wire::{
    ClockHealth, EnvelopeAcceptStatus, GetInboxQuery, GetInboxResponse, HealthResponse,
    HealthStatus, InboxItem, PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest,
    PostReceiptResponse, ReceiptStatus, ValidatedEnvelope, compute_effective_expires_at_ms,
    sha256_hex, validate_opaque_id, validate_relay_clock,
};

#[cfg(test)]
mod tests {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use ed25519_dalek::SigningKey;
    use rand_core::OsRng;

    use super::*;
    use crate::samples::SAMPLE_NOW_MS;

    fn test_key(version: u32, fill: u8) -> RelaySigningKey {
        RelaySigningKey::new(version, [fill; 32])
    }

    #[test]
    fn outer_envelope_rejects_unknown_plaintext_fields() {
        let json_with_leak = serde_json::json!({
            "version": 1,
            "delivery_id": "dlv_0123456789abcdef",
            "mailbox_handle": "mbx_0123456789abcdef",
            "expires_at_ms": SAMPLE_NOW_MS + 60_000,
            "payload_len": 4,
            "ciphertext_b64": STANDARD.encode(b"test"),
            "nickname": "Alice"
        });
        let parsed: Result<PostEnvelopeRequest, _> = serde_json::from_value(json_with_leak);
        assert!(parsed.is_err(), "外层信封必须拒绝明文昵称等未知字段");

        let json_with_msg_id = serde_json::json!({
            "version": 1,
            "delivery_id": "dlv_0123456789abcdef",
            "mailbox_handle": "mbx_0123456789abcdef",
            "expires_at_ms": SAMPLE_NOW_MS + 60_000,
            "payload_len": 4,
            "ciphertext_b64": STANDARD.encode(b"test"),
            "message_id": "msg_secret_123"
        });
        let parsed2: Result<PostEnvelopeRequest, _> = serde_json::from_value(json_with_msg_id);
        assert!(parsed2.is_err(), "外层信封必须拒绝业务 message_id");
    }

    #[test]
    fn outer_envelope_validates_length_and_hash() {
        let req = samples::sample_post_envelope_request();
        let validated = req
            .validate(DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES)
            .expect("样本信封应通过校验");
        assert_eq!(validated.decoded_ciphertext.len(), req.payload_len);
        assert_eq!(validated.payload_sha256_hex.len(), 64);

        let mut tampered = req.clone();
        tampered.payload_len += 1;
        assert!(matches!(
            tampered.validate(DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES),
            Err(ProtocolError::PayloadLengthMismatch { .. })
        ));

        let oversize = req.validate(4);
        assert!(matches!(
            oversize,
            Err(ProtocolError::PayloadTooLarge { .. })
        ));
    }

    #[test]
    fn seven_day_expiry_cap_and_clock_boundaries() {
        let now = SAMPLE_NOW_MS;
        let cap = now + MAX_ENVELOPE_TTL_MS;

        // 正常 3 天到期：保持客户端声明固定值
        let eff = compute_effective_expires_at_ms(
            now + 3 * 86_400_000,
            now,
            DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS,
        )
        .unwrap();
        assert_eq!(eff, now + 3 * 86_400_000);

        // 客户端轻微超前（7d + 5min 在 15min 窗口内）：截断至 now + 7d
        let eff_capped = compute_effective_expires_at_ms(
            cap + 5 * 60_000,
            now,
            DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS,
        )
        .unwrap();
        assert_eq!(eff_capped, cap);

        // 客户端远超窗口（7d + 2h）：拒绝
        assert!(matches!(
            compute_effective_expires_at_ms(
                cap + 2 * 3_600_000,
                now,
                DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS
            ),
            Err(ProtocolError::ExpiryOutOfWindow { .. })
        ));

        // 已到期：返回 Expired
        assert!(matches!(
            compute_effective_expires_at_ms(now, now, DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS),
            Err(ProtocolError::EnvelopeExpired { .. })
        ));

        // 本地时钟异常（低于 2024 基准）：返回 ClockUntrusted
        assert!(matches!(
            compute_effective_expires_at_ms(10_000, 1_000, DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS),
            Err(ProtocolError::ClockUntrusted { .. })
        ));
    }

    #[test]
    fn capability_tokens_separate_read_write_ack_and_support_rotation_and_revocation() {
        let k1 = test_key(1, 0x11);
        let k2 = test_key(2, 0x22);
        let mut ring = CapabilityKeyRing::new(k1.clone());
        let mut revocations = InMemoryRevocationStore::new();

        let write_claims = CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: "tok_write_0001".into(),
            key_version: 1,
            relay_id: "relay-n1".into(),
            mailbox_handle: "mbx_alice_001".into(),
            device_id: None,
            scope: CapabilityScope::Write {
                grant: WriteGrantKind::TempInvite { max_envelopes: 1 },
            },
            issued_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: SAMPLE_NOW_MS + 3_600_000,
            max_payload_bytes: Some(DEFAULT_TEMP_INVITE_MAX_PAYLOAD_BYTES),
        };
        let write_tok = sign_capability_token(&write_claims, &k1).unwrap();

        // 密钥轮换至 v2 后，v1 签发令牌在退役前仍有效
        ring.rotate(k2.clone()).unwrap();
        let verified = verify_capability_token(
            &write_tok,
            &ring,
            "relay-n1",
            SAMPLE_NOW_MS + 1_000,
            &revocations,
        )
        .unwrap();
        assert_eq!(
            require_write_scope(&verified, "mbx_alice_001", 1024).unwrap(),
            &WriteGrantKind::TempInvite { max_envelopes: 1 }
        );

        // Write 令牌绝不能用于 Read 或 Ack
        assert!(matches!(
            require_read_scope(&verified, Some("mbx_alice_001"), None),
            Err(ProtocolError::ForbiddenScope(_))
        ));
        assert!(matches!(
            require_ack_scope(&verified, "relay-n1", "mbx_alice_001", None),
            Err(ProtocolError::ForbiddenScope(_))
        ));

        // 超过单令牌体积上限必须拒绝
        assert!(matches!(
            require_write_scope(
                &verified,
                "mbx_alice_001",
                DEFAULT_TEMP_INVITE_MAX_PAYLOAD_BYTES + 1
            ),
            Err(ProtocolError::PayloadTooLarge { .. })
        ));

        // 跨驿站节点使用必须 403 拒绝
        assert!(matches!(
            verify_capability_token(
                &write_tok,
                &ring,
                "relay-n2",
                SAMPLE_NOW_MS + 1_000,
                &revocations
            ),
            Err(ProtocolError::ForbiddenScope(_))
        ));

        // 撤销后立即拒收
        revocations.revoke(RevocationEntry {
            token_id: "tok_write_0001".into(),
            mailbox_handle: "mbx_alice_001".into(),
            revoked_at_ms: SAMPLE_NOW_MS + 2_000,
            expires_at_ms: SAMPLE_NOW_MS + 3_600_000,
            reason: RevocationReason::InviteConsumed,
        });
        assert!(matches!(
            verify_capability_token(
                &write_tok,
                &ring,
                "relay-n1",
                SAMPLE_NOW_MS + 3_000,
                &revocations
            ),
            Err(ProtocolError::TokenRevoked(_))
        ));

        // 退役旧密钥 v1 后，即使未撤销也无法验签
        ring.retire_version(1).unwrap();
        assert!(matches!(
            verify_capability_token(
                &write_tok,
                &ring,
                "relay-n1",
                SAMPLE_NOW_MS + 1_000,
                &EmptyRevocationLookup
            ),
            Err(ProtocolError::Unauthorized(_))
        ));

        // Ack 令牌强制绑定 device_id
        let ack_claims = CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: "tok_ack_0002".into(),
            key_version: 2,
            relay_id: "relay-n1".into(),
            mailbox_handle: "mbx_alice_001".into(),
            device_id: Some("dev_alice_01".into()),
            scope: CapabilityScope::Ack,
            issued_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: SAMPLE_NOW_MS + 3_600_000,
            max_payload_bytes: None,
        };
        let ack_tok = sign_capability_token(&ack_claims, &k2).unwrap();
        let verified_ack = verify_capability_token(
            &ack_tok,
            &ring,
            "relay-n1",
            SAMPLE_NOW_MS + 1_000,
            &EmptyRevocationLookup,
        )
        .unwrap();
        require_ack_scope(
            &verified_ack,
            "relay-n1",
            "mbx_alice_001",
            Some("dev_alice_01"),
        )
        .unwrap();
        assert!(matches!(
            require_ack_scope(
                &verified_ack,
                "relay-n1",
                "mbx_alice_001",
                Some("dev_bob_02")
            ),
            Err(ProtocolError::ForbiddenScope(_))
        ));
    }

    #[test]
    fn replica_ack_token_is_strictly_bound_to_relay_mailbox_delivery_and_hash() {
        let k1 = test_key(1, 0x33);
        let ring_n1 = CapabilityKeyRing::new(k1.clone());
        let ring_n2 = CapabilityKeyRing::new(test_key(1, 0x44));
        let digest = sha256_hex(b"ciphertext-1");

        let ack = mint_replica_ack_token(&k1, "relay-n1", "mbx_0001", "dlv_0001", &digest);
        verify_replica_ack_token(&ack, &ring_n1, "relay-n1", "mbx_0001", "dlv_0001", &digest)
            .unwrap();

        // 跨节点复用被拒
        assert!(
            verify_replica_ack_token(&ack, &ring_n2, "relay-n2", "mbx_0001", "dlv_0001", &digest)
                .is_err()
        );
        // 同密钥跨 relay_id 被拒
        assert!(
            verify_replica_ack_token(&ack, &ring_n1, "relay-n2", "mbx_0001", "dlv_0001", &digest)
                .is_err()
        );
        // 跨副本 delivery_id 被拒
        assert!(
            verify_replica_ack_token(&ack, &ring_n1, "relay-n1", "mbx_0001", "dlv_0002", &digest)
                .is_err()
        );
        // 跨信箱被拒
        assert!(
            verify_replica_ack_token(&ack, &ring_n1, "relay-n1", "mbx_0002", "dlv_0001", &digest)
                .is_err()
        );
    }

    #[test]
    fn signed_invite_and_relay_route_anti_rollback() {
        let sk = SigningKey::generate(&mut OsRng);
        let pub_b64 = STANDARD.encode(sk.verifying_key().to_bytes());
        let (_, hpke_pub_b64) = generate_contact_encryption_keypair().unwrap();
        let fp = derive_identity_fingerprint(&sk.verifying_key().to_bytes());
        assert_eq!(fp.len(), 64);
        assert_eq!(format_safety_fingerprint(&fp).len(), 32 + 7);

        let route_v1 = SignedRelayRouteList::sign(
            RelayRoutePayload {
                version: PROTOCOL_VERSION,
                owner_identity_pubkey_b64: pub_b64.clone(),
                owner_device_id: "dev_alice_01".into(),
                route_version: 1,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
                relays: vec![RelayEndpointDescriptor {
                    relay_id: "relay-selfhost-n1".into(),
                    base_url: "https://relay-n1.example.org".into(),
                    mailbox_handle: "mbx_temp_invite_01".into(),
                    write_token: "wycap1.dummy.token".into(),
                    priority: 0,
                }],
            },
            &sk,
            false,
        )
        .unwrap();

        // v1 首次接收通过；重放 v1 被防回滚拒绝
        route_v1
            .verify(
                &sk.verifying_key().to_bytes(),
                0,
                SAMPLE_NOW_MS + 5_000,
                false,
            )
            .unwrap();
        assert!(matches!(
            route_v1.verify(
                &sk.verifying_key().to_bytes(),
                1,
                SAMPLE_NOW_MS + 5_000,
                false
            ),
            Err(ProtocolError::RouteVersionRollback {
                received: 1,
                last_accepted: 1
            })
        ));

        // 构造单次加友邀请口令
        let invite = SignedContactInvite::sign(
            ContactInvitePayload {
                version: PROTOCOL_VERSION,
                invite_id: "inv_random_99887766".into(),
                inviter_display_name: "林清".into(),
                inviter_identity_pubkey_b64: pub_b64,
                inviter_hpke_pubkey_b64: hpke_pub_b64,
                inviter_device_id: "dev_alice_01".into(),
                identity_fingerprint: fp,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 3_600_000,
                temp_inbox_routes: route_v1,
            },
            &sk,
            false,
        )
        .unwrap();

        let code = invite.encode_invite_code().unwrap();
        assert!(code.starts_with(INVITE_CODE_PREFIX));
        let decoded =
            SignedContactInvite::decode_unexpired_checked(&code, SAMPLE_NOW_MS + 10_000, false)
                .unwrap();
        assert_eq!(decoded, invite);

        // 严禁接受外部 URL
        assert!(
            SignedContactInvite::decode_and_verify_signature(
                "https://evil.example.com/invite",
                false
            )
            .is_err()
        );

        // 过期邀请拒绝
        assert!(matches!(
            SignedContactInvite::decode_unexpired_checked(&code, SAMPLE_NOW_MS + 4_000_000, false),
            Err(ProtocolError::EnvelopeExpired { .. })
        ));
    }

    #[test]
    fn two_relay_invite_code_stays_within_qr_byte_capacity() {
        let sk = SigningKey::generate(&mut OsRng);
        let pub_b64 = STANDARD.encode(sk.verifying_key().to_bytes());
        let (_, hpke_pub_b64) = generate_contact_encryption_keypair().unwrap();
        let fp = derive_identity_fingerprint(&sk.verifying_key().to_bytes());
        let routes = SignedRelayRouteList::sign(
            RelayRoutePayload {
                version: PROTOCOL_VERSION,
                owner_identity_pubkey_b64: pub_b64.clone(),
                owner_device_id: "dev_qr_capacity_01".into(),
                route_version: 1,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 3_600_000,
                relays: vec![
                    RelayEndpointDescriptor {
                        relay_id: "relay-n1".into(),
                        base_url: "https://relay-n1.example.org".into(),
                        mailbox_handle: "mbx_invite_mailbox_n1_0123456789abcdef".into(),
                        write_token: "wycap1.contact.n1.".to_string() + &"a".repeat(96),
                        priority: 0,
                    },
                    RelayEndpointDescriptor {
                        relay_id: "relay-n2".into(),
                        base_url: "https://relay-n2.example.org".into(),
                        mailbox_handle: "mbx_invite_mailbox_n2_0123456789abcdef".into(),
                        write_token: "wycap1.contact.n2.".to_string() + &"b".repeat(96),
                        priority: 1,
                    },
                ],
            },
            &sk,
            false,
        )
        .unwrap();
        let invite = SignedContactInvite::sign(
            ContactInvitePayload {
                version: PROTOCOL_VERSION,
                invite_id: "inv_qr_capacity_0123456789abcdef".into(),
                inviter_display_name: "OpenChat 测试用户".into(),
                inviter_identity_pubkey_b64: pub_b64,
                inviter_hpke_pubkey_b64: hpke_pub_b64,
                inviter_device_id: "dev_qr_capacity_01".into(),
                identity_fingerprint: fp,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 3_600_000,
                temp_inbox_routes: routes,
            },
            &sk,
            false,
        )
        .unwrap();
        let code = invite.encode_invite_code().unwrap();
        assert!(code.len() < 2_953, "邀请口令不得超过 QR byte mode 容量");
    }

    #[test]
    fn group_invite_prevents_third_party_hijack_and_enforces_20_cap() {
        let owner_sk = SigningKey::generate(&mut OsRng);
        let owner_pub_b64 = STANDARD.encode(owner_sk.verifying_key().to_bytes());
        let invite = SignedGroupInvite::sign(
            GroupInvitePayload {
                group_id: "grp_family_001".into(),
                group_name: "周末徒步小群".into(),
                invite_id: "ginv_0001_for_charlie".into(),
                owner_identity_id: "id_alice_001".into(),
                owner_identity_pubkey_b64: owner_pub_b64,
                owner_device_id: "dev_alice_01".into(),
                invitee_identity_id: "id_charlie_003".into(),
                current_epoch: 1,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
                member_summary: vec![GroupMemberHint {
                    identity_id: "id_alice_001".into(),
                    display_name: "林清".into(),
                }],
            },
            &owner_sk,
        )
        .unwrap();

        // 目标受邀者 C 校验通过
        invite
            .verify_for_invitee(
                &owner_sk.verifying_key().to_bytes(),
                "id_charlie_003",
                SAMPLE_NOW_MS + 5_000,
            )
            .unwrap();

        // 第三方 D 转用发给 C 的邀请必须被拒
        assert!(matches!(
            invite.verify_for_invitee(
                &owner_sk.verifying_key().to_bytes(),
                "id_dave_004",
                SAMPLE_NOW_MS + 5_000
            ),
            Err(ProtocolError::ForbiddenScope(_))
        ));

        // 20 人硬上限（含群主 + 待处理邀请预留名额）
        check_group_capacity(18, 2, 0).unwrap();
        check_group_capacity(17, 2, 1).unwrap();
        assert!(matches!(
            check_group_capacity(18, 2, 1),
            Err(ProtocolError::GroupCapacityExceeded {
                attempted: 21,
                max: 20
            })
        ));
    }

    #[test]
    fn monotonic_delivery_state_and_frozen_recipient_snapshot() {
        use MessageDeliveryState::*;
        assert_eq!(Pending.merge_transition(RelayAccepted), RelayAccepted);
        assert_eq!(
            RelayAccepted.merge_transition(DeviceDelivered),
            DeviceDelivered
        );
        // 终态不可降级
        assert_eq!(
            DeviceDelivered.merge_transition(RelayAccepted),
            DeviceDelivered
        );
        assert_eq!(
            DeviceDelivered.merge_transition(ExpiredUnconfirmed),
            DeviceDelivered
        );
        // 迟到有效回执可将到期未确认升级至已收到
        assert_eq!(
            ExpiredUnconfirmed.merge_transition(DeviceDelivered),
            DeviceDelivered
        );
        // 迟到节点接纳不可覆盖到期未确认
        assert_eq!(
            ExpiredUnconfirmed.merge_transition(RelayAccepted),
            ExpiredUnconfirmed
        );

        // 发送时冻结快照：自动排除发送者自身，不受后续成员变动影响
        let mut snap = RecipientSnapshot::freeze(
            "msg_001",
            "grp_001",
            2,
            SAMPLE_NOW_MS,
            "dev_alice_01",
            vec![
                ("id_alice".into(), "dev_alice_01".into()),
                ("id_bob".into(), "dev_bob_01".into()),
                ("id_charlie".into(), "dev_charlie_01".into()),
            ],
        );
        assert_eq!(snap.delivered_ratio(), (0, 2));
        assert!(snap.apply_device_state(
            "dev_bob_01",
            ReplicaDeliveryState::DeviceDelivered,
            SAMPLE_NOW_MS + 100
        ));
        assert_eq!(snap.delivered_ratio(), (1, 2));
        assert_eq!(snap.group_summary_label(), "1/2 台成员设备已收到");
        // 迟到节点寄存状态绝不把 Bob 退回
        assert!(!snap.apply_device_state(
            "dev_bob_01",
            ReplicaDeliveryState::RelayAccepted,
            SAMPLE_NOW_MS + 200
        ));
        // 新加入的 Dave 不在冻结分母中，无法改写旧消息分母
        assert!(!snap.apply_device_state(
            "dev_dave_01",
            ReplicaDeliveryState::DeviceDelivered,
            SAMPLE_NOW_MS + 300
        ));
        assert_eq!(snap.delivered_ratio(), (1, 2));
    }

    #[test]
    fn all_contract_samples_roundtrip_cleanly() {
        let env_req = samples::sample_post_envelope_request();
        let env_req_json = serde_json::to_string(&env_req).unwrap();
        assert_eq!(
            serde_json::from_str::<PostEnvelopeRequest>(&env_req_json).unwrap(),
            env_req
        );

        let env_resp = samples::sample_post_envelope_response();
        let env_resp_json = serde_json::to_string(&env_resp).unwrap();
        assert_eq!(
            serde_json::from_str::<PostEnvelopeResponse>(&env_resp_json).unwrap(),
            env_resp
        );

        let inbox = samples::sample_get_inbox_response();
        let inbox_json = serde_json::to_string(&inbox).unwrap();
        assert_eq!(
            serde_json::from_str::<GetInboxResponse>(&inbox_json).unwrap(),
            inbox
        );

        let rcpt_req = samples::sample_post_receipt_request();
        rcpt_req.validate().unwrap();
        let rcpt_resp = samples::sample_post_receipt_response();
        assert_eq!(
            serde_json::from_str::<PostReceiptResponse>(
                &serde_json::to_string(&rcpt_resp).unwrap()
            )
            .unwrap(),
            rcpt_resp
        );

        let health = samples::sample_health_response();
        let health_json = serde_json::to_string(&health).unwrap();
        assert!(!health_json.contains("mbx_"));
        assert_eq!(
            serde_json::from_str::<HealthResponse>(&health_json).unwrap(),
            health
        );

        let err = samples::sample_error_quota_exceeded();
        assert_eq!(err.error_code.http_status(), 507);
        assert!(err.error_code.is_retryable());

        let inner_text = samples::sample_inner_text_envelope();
        inner_text.validate().unwrap();
        let inner_rcpt = samples::sample_inner_delivery_receipt();
        inner_rcpt.validate().unwrap();
        let inner_rcpt_json = serde_json::to_string(&inner_rcpt).unwrap();
        assert!(!inner_rcpt_json.contains("read_at"));
    }

    #[test]
    fn contact_handshake_and_bearer_and_query_validation() {
        assert_eq!(parse_bearer_token("Bearer tok_abc").unwrap(), "tok_abc");
        assert_eq!(parse_bearer_token("bearer tok_abc").unwrap(), "tok_abc");
        assert!(parse_bearer_token("Basic abc").is_err());
        assert!(parse_bearer_token("Bearer ").is_err());

        let (c, l) = GetInboxQuery::default().normalized().unwrap();
        assert_eq!((c, l), (0, DEFAULT_INBOX_LIMIT));
        assert!(
            GetInboxQuery {
                cursor: Some(1),
                limit: Some(0)
            }
            .normalized()
            .is_err()
        );
        assert!(
            GetInboxQuery {
                cursor: Some(1),
                limit: Some(MAX_INBOX_LIMIT + 1)
            }
            .normalized()
            .is_err()
        );

        let alice_sk = SigningKey::generate(&mut OsRng);
        let bob_sk = SigningKey::generate(&mut OsRng);
        let (alice_hpke_secret, alice_hpke_pubkey_b64) =
            generate_contact_encryption_keypair().unwrap();
        let (bob_hpke_secret, bob_hpke_pubkey_b64) = generate_contact_encryption_keypair().unwrap();
        let alice_pub = STANDARD.encode(alice_sk.verifying_key().to_bytes());
        let bob_pub = STANDARD.encode(bob_sk.verifying_key().to_bytes());

        let bob_routes = SignedRelayRouteList::sign(
            RelayRoutePayload {
                version: PROTOCOL_VERSION,
                owner_identity_pubkey_b64: bob_pub.clone(),
                owner_device_id: "dev_bob_01".into(),
                route_version: 1,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
                relays: vec![RelayEndpointDescriptor {
                    relay_id: "relay-n1".into(),
                    base_url: "http://127.0.0.1:8443".into(),
                    mailbox_handle: "mbx_bob_contact_01".into(),
                    write_token: "wycap1.bob.write".into(),
                    priority: 0,
                }],
            },
            &bob_sk,
            true,
        )
        .unwrap();

        let mut req = ContactVerifyRequest {
            invite_id: "inv_0001_ab".into(),
            requester_identity_pubkey_b64: bob_pub,
            requester_device_id: "dev_bob_01".into(),
            requester_hpke_pubkey_b64: bob_hpke_pubkey_b64.clone(),
            encrypted_payload_b64: encrypt_contact_request_sensitive(
                &alice_hpke_pubkey_b64,
                "inv_0001_ab",
                &ContactVerifyRequestSensitive {
                    requester_display_name: "周明".into(),
                    key_package_b64: STANDARD.encode(b"kp-bytes"),
                    relay_routes: bob_routes,
                },
            )
            .unwrap(),
            requested_at_ms: SAMPLE_NOW_MS + 100,
            signature_b64: String::new(),
        };
        req.sign_in_place(&bob_sk).unwrap();
        req.verify(SAMPLE_NOW_MS + 200, true).unwrap();
        let req_json = serde_json::to_string(&req).unwrap();
        assert!(!req_json.contains("周明"));
        assert!(!req_json.contains("kp-bytes"));
        assert!(!req_json.contains("requester_display_name"));
        let mut legacy_request: serde_json::Value = serde_json::from_str(&req_json).unwrap();
        legacy_request["requester_display_name"] = serde_json::json!("明文绕路");
        assert!(serde_json::from_value::<ContactVerifyRequest>(legacy_request).is_err());
        // 生产模式拒绝解密后的非 HTTPS 路由
        let opened_req = decrypt_contact_request_sensitive(&alice_hpke_secret, &req).unwrap();
        assert!(
            opened_req
                .relay_routes
                .verify(
                    &bob_sk.verifying_key().to_bytes(),
                    0,
                    SAMPLE_NOW_MS + 200,
                    false
                )
                .is_err()
        );

        let alice_routes = SignedRelayRouteList::sign(
            RelayRoutePayload {
                version: PROTOCOL_VERSION,
                owner_identity_pubkey_b64: alice_pub.clone(),
                owner_device_id: "dev_alice_01".into(),
                route_version: 1,
                issued_at_ms: SAMPLE_NOW_MS,
                expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
                relays: vec![RelayEndpointDescriptor {
                    relay_id: "relay-n1".into(),
                    base_url: "https://relay-n1.example.org".into(),
                    mailbox_handle: "mbx_alice_contact_01".into(),
                    write_token: "wycap1.alice.write".into(),
                    priority: 0,
                }],
            },
            &alice_sk,
            false,
        )
        .unwrap();

        let mut accept = ContactVerifyAccept {
            invite_id: "inv_0001_ab".into(),
            conversation_id: "conv_dm_001".into(),
            accepter_identity_pubkey_b64: alice_pub,
            accepter_device_id: "dev_alice_01".into(),
            encrypted_payload_b64: encrypt_contact_accept_sensitive(
                &bob_hpke_pubkey_b64,
                "inv_0001_ab",
                &ContactVerifyAcceptSensitive {
                    accepter_display_name: "林清".into(),
                    mls_welcome_b64: STANDARD.encode(b"welcome-bytes"),
                    ratchet_tree_b64: None,
                    relay_routes: alice_routes,
                },
            )
            .unwrap(),
            accepted_at_ms: SAMPLE_NOW_MS + 300,
            signature_b64: String::new(),
        };
        accept.sign_in_place(&alice_sk).unwrap();
        accept
            .verify(
                &alice_sk.verifying_key().to_bytes(),
                SAMPLE_NOW_MS + 400,
                false,
            )
            .unwrap();
        let opened_accept = decrypt_contact_accept_sensitive(&bob_hpke_secret, &accept).unwrap();
        assert_eq!(opened_accept.accepter_display_name, "林清");
        let accept_json = serde_json::to_string(&accept).unwrap();
        assert!(!accept_json.contains("林清"));
        assert!(!accept_json.contains("welcome-bytes"));
        // 公钥不匹配被拒
        assert!(
            accept
                .verify(
                    &bob_sk.verifying_key().to_bytes(),
                    SAMPLE_NOW_MS + 400,
                    false,
                )
                .is_err()
        );

        // 群 EpochCommit 必须严格 +1
        let bad_commit = GroupEpochCommitPayload {
            group_id: "grp_alpha_01".into(),
            previous_epoch: 2,
            new_epoch: 4,
            commit_id: "cmt_00000004".into(),
            change_kind: GroupChangeKind::MemberRemoved,
            affected_identity_id: Some("id_bob_01".into()),
            committed_at_ms: SAMPLE_NOW_MS,
            mls_commit_b64: STANDARD.encode(b"commit"),
            mls_welcome_b64: None,
            member_routes: vec![],
        };
        assert!(bad_commit.validate().is_err());
    }
}
