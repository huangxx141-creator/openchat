//! 客户端间端到端（E2E）密文内层业务负载契约。
//!
//! 关键边界：
//! - 本模块所有类型**仅存在于 OpenMLS 或端到端密文内部**，驿站节点永远不得解析、索引或落盘其中的明文字段。
//! - 包含单聊/群聊文本消息、定向已保存回执（绝无已读回执）、群邀请/接受/拒绝/取消、
//!   群 EpochCommit/Welcome、签名节点路由更新、普通成员退群请求与首次加友确认载荷。

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier};
use serde::{Deserialize, Serialize};

use crate::constants::{MAX_GROUP_NAME_CHARS, MAX_TEXT_MESSAGE_BYTES, PROTOCOL_VERSION};
use crate::error::ProtocolError;
use crate::identity::{SignedRelayRouteList, decode_ed25519_pubkey};
use crate::model::ConversationKind;
use crate::wire::validate_opaque_id;

const DOMAIN_GROUP_INVITE: &[u8] = b"weiyi-group-invite-v1\0";
const DOMAIN_CONTACT_REQ: &[u8] = b"weiyi-contact-req-v1\0";
const DOMAIN_CONTACT_ACCEPT: &[u8] = b"weiyi-contact-accept-v1\0";

/// 存放在 `PostEnvelopeRequest.ciphertext_b64` 内的最外层端到端封装容器。
///
/// 驿站仅将其整体视为不透明字节串；收件客户端根据此封装区分首次建链握手包与 OpenMLS 密文包。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "frame_kind", rename_all = "snake_case")]
pub enum CiphertextContainer {
    /// 首次扫码/口令后投递至临时邀请信箱的加友确认请求。
    ContactVerifyRequest(ContactVerifyRequest),
    /// 邀请人确认加友后发回的双设备 MLS Welcome 与永久收件节点路由。
    ContactVerifyAccept(ContactVerifyAccept),
    /// OpenMLS `PrivateMessage` 应用密文（解密后即 `InnerEnvelope`）。
    MlsApplication {
        group_id_hint_b64: String,
        mls_message_b64: String,
    },
    /// OpenMLS `Welcome` 密文（用于建立双设备单聊或拉新成员入群）。
    MlsWelcome {
        mls_welcome_b64: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        ratchet_tree_b64: Option<String>,
    },
    /// OpenMLS `Commit` 密文（按 Epoch 严格递增顺序生效）。
    MlsCommit {
        group_id_hint_b64: String,
        epoch: u64,
        mls_commit_b64: String,
    },
}

/// OpenMLS 解密后的统一业务内层信封。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InnerEnvelope {
    pub version: u8,
    pub payload: InnerBusinessPayload,
}

impl InnerEnvelope {
    pub fn new(payload: InnerBusinessPayload) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            payload,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        self.payload.validate()
    }
}

/// 端到端解密后的业务负载枚举（严禁包含朋友圈或任何未授权功能）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InnerBusinessPayload {
    /// 单聊或群聊纯文本/emoji/多行消息。
    TextMessage(TextMessagePayload),
    /// 定向端到端“已保存回执”（绝非已读回执，群内绝不广播）。
    DeliveryReceipt(E2eDeliveryReceipt),
    /// 群主发给特定已验证联系人的入群邀请（密码学绑定受邀者，防转用）。
    GroupInvite(SignedGroupInvite),
    /// 受邀者接受群邀请并提交最新 OpenMLS KeyPackage 与签名路由。
    GroupInviteAccept(GroupInviteAcceptPayload),
    /// 受邀者拒绝群邀请。
    GroupInviteReject(GroupInviteRejectPayload),
    /// 群主取消待处理群邀请。
    GroupInviteCancel(GroupInviteCancelPayload),
    /// 群主提交成员变更后的 EpochCommit / Welcome 通知负载。
    GroupEpochCommit(GroupEpochCommitPayload),
    /// 普通成员向群主提交退群请求。
    GroupLeaveRequest(GroupLeaveRequestPayload),
    /// 收件方通过既有加密会话发布的签名节点路由更新。
    RelayRouteUpdate(RelayRouteUpdatePayload),
}

impl InnerBusinessPayload {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Self::TextMessage(m) => m.validate(),
            Self::DeliveryReceipt(r) => r.validate(),
            Self::GroupInvite(i) => i.payload.validate(),
            Self::GroupInviteAccept(a) => a.validate(),
            Self::GroupInviteReject(r) => {
                validate_opaque_id(&r.group_id, "group_id")?;
                validate_opaque_id(&r.invite_id, "invite_id")?;
                validate_opaque_id(&r.invitee_identity_id, "invitee_identity_id")
            }
            Self::GroupInviteCancel(c) => {
                validate_opaque_id(&c.group_id, "group_id")?;
                validate_opaque_id(&c.invite_id, "invite_id")?;
                validate_opaque_id(&c.owner_identity_id, "owner_identity_id")
            }
            Self::GroupEpochCommit(c) => c.validate(),
            Self::GroupLeaveRequest(l) => {
                validate_opaque_id(&l.group_id, "group_id")?;
                validate_opaque_id(&l.requester_identity_id, "requester_identity_id")?;
                validate_opaque_id(&l.requester_device_id, "requester_device_id")
            }
            Self::RelayRouteUpdate(u) => {
                u.signed_routes.payload.validate(true)?;
                if let Some(rr) = &u.receipt_routes {
                    rr.payload.validate(true)?;
                }
                Ok(())
            }
        }
    }
}

/// 单聊/群聊文本消息载荷（仅文字、emoji、多行输入）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextMessagePayload {
    pub conversation_id: String,
    pub conversation_kind: ConversationKind,
    /// 业务消息 ID（仅存在密文内部与端上加密库，绝不泄露至驿站外层信封）。
    pub message_id: String,
    pub sender_identity_id: String,
    pub sender_device_id: String,
    pub epoch: u64,
    pub sent_at_ms: u64,
    pub body: String,
}

impl TextMessagePayload {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.conversation_id, "conversation_id")?;
        validate_opaque_id(&self.message_id, "message_id")?;
        validate_opaque_id(&self.sender_identity_id, "sender_identity_id")?;
        validate_opaque_id(&self.sender_device_id, "sender_device_id")?;
        if self.body.is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "body",
                reason: "消息正文不能为空".into(),
            });
        }
        if self.body.len() > MAX_TEXT_MESSAGE_BYTES {
            return Err(ProtocolError::PayloadTooLarge {
                actual: self.body.len(),
                max: MAX_TEXT_MESSAGE_BYTES,
            });
        }
        Ok(())
    }
}

/// 定向端到端“已保存回执”（仅代表接收设备已解密并事务化写入本地加密库，不代表已读）。
///
/// 群聊中仅定向投递回 `target_device_id` 的群回执路由，严禁广播给其他群成员。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct E2eDeliveryReceipt {
    pub conversation_id: String,
    pub message_id: String,
    pub epoch: u64,
    pub target_device_id: String,
    pub receiver_identity_id: String,
    pub receiver_device_id: String,
    pub persisted_at_ms: u64,
}

impl E2eDeliveryReceipt {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.conversation_id, "conversation_id")?;
        validate_opaque_id(&self.message_id, "message_id")?;
        validate_opaque_id(&self.target_device_id, "target_device_id")?;
        validate_opaque_id(&self.receiver_identity_id, "receiver_identity_id")?;
        validate_opaque_id(&self.receiver_device_id, "receiver_device_id")
    }
}

/// 邀请展示用的现有成员摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupMemberHint {
    pub identity_id: String,
    pub display_name: String,
}

/// 群邀请待签名载荷（严格绑定 `invitee_identity_id`，防止第三人 D 盗用发给 C 的邀请）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInvitePayload {
    pub group_id: String,
    pub group_name: String,
    pub invite_id: String,
    pub owner_identity_id: String,
    pub owner_identity_pubkey_b64: String,
    pub owner_device_id: String,
    pub invitee_identity_id: String,
    pub current_epoch: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub member_summary: Vec<GroupMemberHint>,
}

impl GroupInvitePayload {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.group_id, "group_id")?;
        let name_len = self.group_name.trim().chars().count();
        if name_len == 0 || name_len > MAX_GROUP_NAME_CHARS {
            return Err(ProtocolError::InvalidField {
                field: "group_name",
                reason: format!("群名长度必须在 1..={MAX_GROUP_NAME_CHARS} 字符之间"),
            });
        }
        validate_opaque_id(&self.invite_id, "invite_id")?;
        validate_opaque_id(&self.owner_identity_id, "owner_identity_id")?;
        decode_ed25519_pubkey(&self.owner_identity_pubkey_b64)?;
        validate_opaque_id(&self.owner_device_id, "owner_device_id")?;
        validate_opaque_id(&self.invitee_identity_id, "invitee_identity_id")?;
        if self.expires_at_ms <= self.issued_at_ms {
            return Err(ProtocolError::InvalidField {
                field: "expires_at_ms",
                reason: "群邀请到期时间必须晚于签发时间".into(),
            });
        }
        Ok(())
    }

    fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        let json = serde_json::to_vec(self)
            .map_err(|e| ProtocolError::Encoding(format!("序列化 GroupInvitePayload 失败: {e}")))?;
        let mut out = Vec::with_capacity(DOMAIN_GROUP_INVITE.len() + json.len());
        out.extend_from_slice(DOMAIN_GROUP_INVITE);
        out.extend_from_slice(&json);
        Ok(out)
    }
}

/// 经群主身份私钥签名的群邀请结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedGroupInvite {
    pub payload: GroupInvitePayload,
    pub owner_signature_b64: String,
}

impl SignedGroupInvite {
    pub fn sign(
        payload: GroupInvitePayload,
        owner_key: &SigningKey,
    ) -> Result<Self, ProtocolError> {
        payload.validate()?;
        let vk = decode_ed25519_pubkey(&payload.owner_identity_pubkey_b64)?;
        if vk.to_bytes() != owner_key.verifying_key().to_bytes() {
            return Err(ProtocolError::InvalidSignature(
                "群主签发私钥与 owner_identity_pubkey_b64 不一致".into(),
            ));
        }
        let msg = payload.canonical_signing_bytes()?;
        let sig = owner_key.sign(&msg);
        Ok(Self {
            payload,
            owner_signature_b64: STANDARD.encode(sig.to_bytes()),
        })
    }

    /// 校验群主签名、目标受邀者绑定关系及有效期（D 转用发给 C 的邀请将在此处被拒）。
    pub fn verify_for_invitee(
        &self,
        expected_owner_pubkey: &[u8; 32],
        actual_invitee_identity_id: &str,
        now_ms: u64,
    ) -> Result<(), ProtocolError> {
        self.payload.validate()?;
        let vk = decode_ed25519_pubkey(&self.payload.owner_identity_pubkey_b64)?;
        if vk.to_bytes() != *expected_owner_pubkey {
            return Err(ProtocolError::InvalidSignature(
                "群邀请签发者与群主公钥不匹配".into(),
            ));
        }
        if self.payload.invitee_identity_id != actual_invitee_identity_id {
            return Err(ProtocolError::ForbiddenScope(
                "该群邀请绑定至其他受邀者，禁止转用".into(),
            ));
        }
        if now_ms >= self.payload.expires_at_ms {
            return Err(ProtocolError::EnvelopeExpired {
                expires_at_ms: self.payload.expires_at_ms,
                now_ms,
            });
        }
        let sig_bytes = STANDARD
            .decode(&self.owner_signature_b64)
            .map_err(|_| ProtocolError::InvalidSignature("群邀请签名 Base64 无效".into()))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| ProtocolError::InvalidSignature(format!("群邀请签名格式非法: {e}")))?;
        let msg = self.payload.canonical_signing_bytes()?;
        vk.verify(&msg, &sig)
            .map_err(|_| ProtocolError::InvalidSignature("群邀请 Ed25519 验签失败".into()))
    }
}

/// 受邀者接受群邀请载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInviteAcceptPayload {
    pub group_id: String,
    pub invite_id: String,
    pub invitee_identity_id: String,
    pub invitee_device_id: String,
    pub key_package_b64: String,
    pub group_relay_routes: SignedRelayRouteList,
    pub receipt_relay_routes: SignedRelayRouteList,
    pub accepted_at_ms: u64,
}

impl GroupInviteAcceptPayload {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.group_id, "group_id")?;
        validate_opaque_id(&self.invite_id, "invite_id")?;
        validate_opaque_id(&self.invitee_identity_id, "invitee_identity_id")?;
        validate_opaque_id(&self.invitee_device_id, "invitee_device_id")?;
        if self.key_package_b64.trim().is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "key_package_b64",
                reason: "KeyPackage 不能为空".into(),
            });
        }
        self.group_relay_routes.payload.validate(true)?;
        self.receipt_relay_routes.payload.validate(true)?;
        Ok(())
    }
}

/// 受邀者拒绝群邀请载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInviteRejectPayload {
    pub group_id: String,
    pub invite_id: String,
    pub invitee_identity_id: String,
    pub rejected_at_ms: u64,
}

/// 群主取消待处理群邀请载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupInviteCancelPayload {
    pub group_id: String,
    pub invite_id: String,
    pub owner_identity_id: String,
    pub cancelled_at_ms: u64,
}

/// 群成员变更事件类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupChangeKind {
    MemberAdded,
    MemberRemoved,
    MemberLeft,
    KeyUpdate,
}

/// 群 EpochCommit 与随附路由快照通知载荷（由群主单点顺序提交，防止并发分叉）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupEpochCommitPayload {
    pub group_id: String,
    pub previous_epoch: u64,
    pub new_epoch: u64,
    pub commit_id: String,
    pub change_kind: GroupChangeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected_identity_id: Option<String>,
    pub committed_at_ms: u64,
    pub mls_commit_b64: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mls_welcome_b64: Option<String>,
    /// 本次 Epoch 生效后的成员群投递与定向回执签名路由更新。
    pub member_routes: Vec<SignedRelayRouteList>,
}

impl GroupEpochCommitPayload {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.group_id, "group_id")?;
        validate_opaque_id(&self.commit_id, "commit_id")?;
        if self.new_epoch != self.previous_epoch.saturating_add(1) {
            return Err(ProtocolError::InvalidField {
                field: "new_epoch",
                reason: format!(
                    "Epoch 必须严格顺序递增 1: previous={}, new={}",
                    self.previous_epoch, self.new_epoch
                ),
            });
        }
        if self.mls_commit_b64.trim().is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "mls_commit_b64",
                reason: "MLS Commit 不能为空".into(),
            });
        }
        Ok(())
    }
}

/// 普通成员退群请求（发给群主；群主在尚有其他成员时禁止直接退出）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupLeaveRequestPayload {
    pub group_id: String,
    pub requester_identity_id: String,
    pub requester_device_id: String,
    pub current_epoch: u64,
    pub requested_at_ms: u64,
}

/// 节点路由更新作用域。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RouteUpdateScope {
    DirectConversation { conversation_id: String },
    GroupConversation { group_id: String },
}

/// 经既有加密会话发布的收件节点列表更新。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayRouteUpdatePayload {
    pub scope: RouteUpdateScope,
    pub signed_routes: SignedRelayRouteList,
    /// 群聊场景下可选附带定向群回执专用路由更新（仅限 `GroupReceipt` 令牌）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_routes: Option<SignedRelayRouteList>,
}

/// 首次扫码/口令后，发起方向邀请人临时信箱投递的加友确认请求。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactVerifyRequest {
    pub invite_id: String,
    pub requester_identity_pubkey_b64: String,
    pub requester_device_id: String,
    /// 请求方 HPKE 公钥；确认响应使用邀请方公钥加密回传给该密钥对应的本地设备。
    pub requester_hpke_pubkey_b64: String,
    /// `ContactVerifyRequestSensitive` 的 HPKE 信封，严禁回退到旧明文字段。
    pub encrypted_payload_b64: String,
    pub requested_at_ms: u64,
    pub signature_b64: String,
}

impl ContactVerifyRequest {
    fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        #[derive(Serialize)]
        struct Unsigned<'a> {
            invite_id: &'a str,
            requester_identity_pubkey_b64: &'a str,
            requester_device_id: &'a str,
            requester_hpke_pubkey_b64: &'a str,
            encrypted_payload_b64: &'a str,
            requested_at_ms: u64,
        }
        let body = serde_json::to_vec(&Unsigned {
            invite_id: &self.invite_id,
            requester_identity_pubkey_b64: &self.requester_identity_pubkey_b64,
            requester_device_id: &self.requester_device_id,
            requester_hpke_pubkey_b64: &self.requester_hpke_pubkey_b64,
            encrypted_payload_b64: &self.encrypted_payload_b64,
            requested_at_ms: self.requested_at_ms,
        })
        .map_err(|e| ProtocolError::Encoding(format!("序列化 ContactVerifyRequest 失败: {e}")))?;
        let mut out = Vec::with_capacity(DOMAIN_CONTACT_REQ.len() + body.len());
        out.extend_from_slice(DOMAIN_CONTACT_REQ);
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn sign_in_place(&mut self, signing_key: &SigningKey) -> Result<(), ProtocolError> {
        let msg = self.canonical_signing_bytes()?;
        let sig = signing_key.sign(&msg);
        self.signature_b64 = STANDARD.encode(sig.to_bytes());
        Ok(())
    }

    pub fn verify(
        &self,
        _now_ms: u64,
        _allow_insecure_localhost: bool,
    ) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.invite_id, "invite_id")?;
        validate_opaque_id(&self.requester_device_id, "requester_device_id")?;
        let vk = decode_ed25519_pubkey(&self.requester_identity_pubkey_b64)?;
        let hpke_key = STANDARD
            .decode(&self.requester_hpke_pubkey_b64)
            .map_err(|_| ProtocolError::InvalidField {
                field: "requester_hpke_pubkey_b64",
                reason: "请求方 HPKE 公钥 Base64 解码失败".into(),
            })?;
        if hpke_key.len() != 32 {
            return Err(ProtocolError::InvalidField {
                field: "requester_hpke_pubkey_b64",
                reason: "请求方 HPKE X25519 公钥必须为 32 字节".into(),
            });
        }
        if self.encrypted_payload_b64.trim().is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "encrypted_payload_b64",
                reason: "加友请求必须携带 HPKE 密文".into(),
            });
        }
        let sig_bytes = STANDARD
            .decode(&self.signature_b64)
            .map_err(|_| ProtocolError::InvalidSignature("加友请求签名 Base64 无效".into()))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| ProtocolError::InvalidSignature(format!("加友请求签名格式非法: {e}")))?;
        let msg = self.canonical_signing_bytes()?;
        vk.verify(&msg, &sig)
            .map_err(|_| ProtocolError::InvalidSignature("加友请求 Ed25519 验签失败".into()))
    }
}

/// 邀请人确认加友后发回的双设备 MLS Welcome 与永久收件节点路由。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactVerifyAccept {
    pub invite_id: String,
    pub conversation_id: String,
    pub accepter_identity_pubkey_b64: String,
    pub accepter_device_id: String,
    /// `ContactVerifyAcceptSensitive` 的 HPKE 信封，严禁回退到旧明文字段。
    pub encrypted_payload_b64: String,
    pub accepted_at_ms: u64,
    pub signature_b64: String,
}

impl ContactVerifyAccept {
    fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        #[derive(Serialize)]
        struct Unsigned<'a> {
            invite_id: &'a str,
            conversation_id: &'a str,
            accepter_identity_pubkey_b64: &'a str,
            accepter_device_id: &'a str,
            encrypted_payload_b64: &'a str,
            accepted_at_ms: u64,
        }
        let body = serde_json::to_vec(&Unsigned {
            invite_id: &self.invite_id,
            conversation_id: &self.conversation_id,
            accepter_identity_pubkey_b64: &self.accepter_identity_pubkey_b64,
            accepter_device_id: &self.accepter_device_id,
            encrypted_payload_b64: &self.encrypted_payload_b64,
            accepted_at_ms: self.accepted_at_ms,
        })
        .map_err(|e| ProtocolError::Encoding(format!("序列化 ContactVerifyAccept 失败: {e}")))?;
        let mut out = Vec::with_capacity(DOMAIN_CONTACT_ACCEPT.len() + body.len());
        out.extend_from_slice(DOMAIN_CONTACT_ACCEPT);
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn sign_in_place(&mut self, signing_key: &SigningKey) -> Result<(), ProtocolError> {
        let msg = self.canonical_signing_bytes()?;
        let sig = signing_key.sign(&msg);
        self.signature_b64 = STANDARD.encode(sig.to_bytes());
        Ok(())
    }

    pub fn verify(
        &self,
        expected_accepter_pubkey: &[u8; 32],
        _now_ms: u64,
        _allow_insecure_localhost: bool,
    ) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.invite_id, "invite_id")?;
        validate_opaque_id(&self.conversation_id, "conversation_id")?;
        validate_opaque_id(&self.accepter_device_id, "accepter_device_id")?;
        let vk = decode_ed25519_pubkey(&self.accepter_identity_pubkey_b64)?;
        if vk.to_bytes() != *expected_accepter_pubkey {
            return Err(ProtocolError::InvalidSignature(
                "确认加友身份公钥与原邀请人不匹配".into(),
            ));
        }
        if self.encrypted_payload_b64.trim().is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "encrypted_payload_b64",
                reason: "加友确认必须携带 HPKE 密文".into(),
            });
        }
        let sig_bytes = STANDARD
            .decode(&self.signature_b64)
            .map_err(|_| ProtocolError::InvalidSignature("加友确认签名 Base64 无效".into()))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| ProtocolError::InvalidSignature(format!("加友确认签名格式非法: {e}")))?;
        let msg = self.canonical_signing_bytes()?;
        vk.verify(&msg, &sig)
            .map_err(|_| ProtocolError::InvalidSignature("加友确认 Ed25519 验签失败".into()))
    }
}
