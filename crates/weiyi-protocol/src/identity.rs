//! 本地身份指纹、签名收件节点路由列表与短时单次加友邀请（二维码/口令）契约。
//!
//! 去中心化核心判据：
//! - 账号身份密钥在客户端本地生成（Ed25519），不依赖中心账号目录。
//! - 收件节点路由列表必须由收件方身份密钥签名，含单调递增 `route_version` 与 `expires_at_ms`，
//!   拒绝旧版本回滚；不要求包含任何官方节点。
//! - 加友二维码/口令仅接受 `weiyi:v1:invite:<base64url>`，严禁作为外部 HTTP/HTTPS 链接打开。

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::constants::{INVITE_CODE_PREFIX, MAX_DISPLAY_NAME_CHARS, PROTOCOL_VERSION};
use crate::error::ProtocolError;
use crate::wire::validate_opaque_id;

const DOMAIN_IDENTITY_FP: &[u8] = b"weiyi-identity-fp-v1\0";
const DOMAIN_RELAY_ROUTE: &[u8] = b"weiyi-relay-route-v1\0";
const DOMAIN_CONTACT_INVITE: &[u8] = b"weiyi-contact-invite-v1\0";

/// 从 Ed25519 32 字节公钥派生唯一身份指纹（64 位小写十六进制 SHA-256）。
pub fn derive_identity_fingerprint(pubkey: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DOMAIN_IDENTITY_FP);
    hasher.update(pubkey);
    hex::encode(hasher.finalize())
}

/// 将 64 位十六进制指纹格式化为面向用户核对的分段安全码（取前 32 位 hex，每 4 位以 `-` 分隔）。
pub fn format_safety_fingerprint(fingerprint_hex: &str) -> String {
    let upper: String = fingerprint_hex
        .chars()
        .take(32)
        .collect::<String>()
        .to_ascii_uppercase();
    upper
        .as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("-")
}

/// 解析 Base64 编码的 32 字节 Ed25519 公钥。
pub fn decode_ed25519_pubkey(b64: &str) -> Result<VerifyingKey, ProtocolError> {
    let bytes = STANDARD
        .decode(b64)
        .map_err(|_| ProtocolError::InvalidField {
            field: "identity_pubkey_b64",
            reason: "Ed25519 公钥 Base64 解码失败".into(),
        })?;
    let arr: [u8; 32] = bytes.try_into().map_err(|_| ProtocolError::InvalidField {
        field: "identity_pubkey_b64",
        reason: "Ed25519 公钥必须为 32 字节".into(),
    })?;
    VerifyingKey::from_bytes(&arr)
        .map_err(|e| ProtocolError::InvalidSignature(format!("无效的 Ed25519 公钥: {e}")))
}

/// 校验驿站 URL：生产模式强制 `https://`；仅测试环境可显式放行回环 `http://127.0.0.1` 或 `http://localhost`。
pub fn validate_relay_base_url(
    url: &str,
    allow_insecure_localhost: bool,
) -> Result<(), ProtocolError> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_whitespace) {
        return Err(ProtocolError::InvalidField {
            field: "base_url",
            reason: "驿站地址为空、过长或包含空白字符".into(),
        });
    }
    if trimmed.starts_with("https://") && trimmed.len() > "https://".len() {
        return Ok(());
    }
    if allow_insecure_localhost
        && (trimmed.starts_with("http://127.0.0.1:")
            || trimmed.starts_with("http://localhost:")
            || trimmed == "http://127.0.0.1"
            || trimmed == "http://localhost")
    {
        return Ok(());
    }
    Err(ProtocolError::InvalidField {
        field: "base_url",
        reason: "生产驿站地址必须使用 https:// 协议".into(),
    })
}

/// 单个收件驿站端点描述（由收件方签名下发给发件方）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayEndpointDescriptor {
    pub relay_id: String,
    pub base_url: String,
    pub mailbox_handle: String,
    /// 发件方用于向该信箱投递的 Write 能力令牌（按联系/群/群回执/临时邀请最小授权）。
    pub write_token: String,
    /// 优先级（0 为主节点，数字越大优先级越低）。
    pub priority: u8,
}

impl RelayEndpointDescriptor {
    pub fn validate(&self, allow_insecure_localhost: bool) -> Result<(), ProtocolError> {
        validate_opaque_id(&self.relay_id, "relay_id")?;
        validate_relay_base_url(&self.base_url, allow_insecure_localhost)?;
        validate_opaque_id(&self.mailbox_handle, "mailbox_handle")?;
        if self.write_token.trim().is_empty() {
            return Err(ProtocolError::InvalidField {
                field: "write_token",
                reason: "write_token 不能为空".into(),
            });
        }
        Ok(())
    }
}

/// 节点列表签名载荷（经现有加密会话发布，支持单调版本与防回滚）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayRoutePayload {
    pub version: u8,
    pub owner_identity_pubkey_b64: String,
    pub owner_device_id: String,
    /// 单调递增版本号；接收方必须拒绝 `<= last_accepted_version` 的旧更新。
    pub route_version: u64,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub relays: Vec<RelayEndpointDescriptor>,
}

impl RelayRoutePayload {
    pub fn validate(&self, allow_insecure_localhost: bool) -> Result<VerifyingKey, ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        let vk = decode_ed25519_pubkey(&self.owner_identity_pubkey_b64)?;
        validate_opaque_id(&self.owner_device_id, "owner_device_id")?;
        if self.route_version == 0 {
            return Err(ProtocolError::InvalidField {
                field: "route_version",
                reason: "route_version 必须从 1 开始单调递增".into(),
            });
        }
        if self.expires_at_ms <= self.issued_at_ms {
            return Err(ProtocolError::InvalidField {
                field: "expires_at_ms",
                reason: "节点路由有效期必须晚于签发时间".into(),
            });
        }
        if self.relays.is_empty() || self.relays.len() > 8 {
            return Err(ProtocolError::InvalidField {
                field: "relays",
                reason: "收件节点列表数量必须在 1..=8 之间".into(),
            });
        }
        for r in &self.relays {
            r.validate(allow_insecure_localhost)?;
        }
        Ok(vk)
    }

    fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        let json = serde_json::to_vec(self)
            .map_err(|e| ProtocolError::Encoding(format!("序列化 RelayRoutePayload 失败: {e}")))?;
        let mut out = Vec::with_capacity(DOMAIN_RELAY_ROUTE.len() + json.len());
        out.extend_from_slice(DOMAIN_RELAY_ROUTE);
        out.extend_from_slice(&json);
        Ok(out)
    }
}

/// 经收件方 Ed25519 身份密钥签名的收件节点描述列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedRelayRouteList {
    pub payload: RelayRoutePayload,
    pub signature_b64: String,
}

impl SignedRelayRouteList {
    /// 由收件方身份私钥签发节点路由列表。
    pub fn sign(
        payload: RelayRoutePayload,
        signing_key: &SigningKey,
        allow_insecure_localhost: bool,
    ) -> Result<Self, ProtocolError> {
        let expected_vk = payload.validate(allow_insecure_localhost)?;
        if expected_vk.to_bytes() != signing_key.verifying_key().to_bytes() {
            return Err(ProtocolError::InvalidSignature(
                "签发私钥与 payload.owner_identity_pubkey_b64 不一致".into(),
            ));
        }
        let msg = payload.canonical_signing_bytes()?;
        let sig = signing_key.sign(&msg);
        Ok(Self {
            payload,
            signature_b64: STANDARD.encode(sig.to_bytes()),
        })
    }

    /// 校验签名、签发者身份一致性、有效期及单调递增防回滚。
    pub fn verify(
        &self,
        expected_owner_pubkey: &[u8; 32],
        last_accepted_version: u64,
        now_ms: u64,
        allow_insecure_localhost: bool,
    ) -> Result<(), ProtocolError> {
        let vk = self.payload.validate(allow_insecure_localhost)?;
        if vk.to_bytes() != *expected_owner_pubkey {
            return Err(ProtocolError::InvalidSignature(
                "节点路由签发者身份公钥与预期联系人不匹配".into(),
            ));
        }
        let sig_bytes = STANDARD
            .decode(&self.signature_b64)
            .map_err(|_| ProtocolError::InvalidSignature("路由签名 Base64 无效".into()))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| ProtocolError::InvalidSignature(format!("路由签名长度或格式非法: {e}")))?;
        let msg = self.payload.canonical_signing_bytes()?;
        vk.verify(&msg, &sig)
            .map_err(|_| ProtocolError::InvalidSignature("节点路由 Ed25519 验签失败".into()))?;

        if self.payload.route_version <= last_accepted_version {
            return Err(ProtocolError::RouteVersionRollback {
                received: self.payload.route_version,
                last_accepted: last_accepted_version,
            });
        }
        if now_ms >= self.payload.expires_at_ms {
            return Err(ProtocolError::EnvelopeExpired {
                expires_at_ms: self.payload.expires_at_ms,
                now_ms,
            });
        }
        Ok(())
    }
}

/// 短时单次使用加友邀请载荷（编码进二维码或口令）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactInvitePayload {
    pub version: u8,
    pub invite_id: String,
    pub inviter_display_name: String,
    pub inviter_identity_pubkey_b64: String,
    /// 邀请方联系人握手 HPKE 公钥（随邀请签名绑定，专用于定向加密确认载荷）。
    pub inviter_hpke_pubkey_b64: String,
    pub inviter_device_id: String,
    pub identity_fingerprint: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    /// 邀请方经签名的临时邀请信箱收件节点描述（可纯自托管，不依赖官方节点）。
    pub temp_inbox_routes: SignedRelayRouteList,
}

impl ContactInvitePayload {
    pub fn validate(&self, allow_insecure_localhost: bool) -> Result<VerifyingKey, ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        validate_opaque_id(&self.invite_id, "invite_id")?;
        let name_len = self.inviter_display_name.trim().chars().count();
        if name_len == 0 || name_len > MAX_DISPLAY_NAME_CHARS {
            return Err(ProtocolError::InvalidField {
                field: "inviter_display_name",
                reason: format!("昵称长度必须在 1..={MAX_DISPLAY_NAME_CHARS} 字符之间"),
            });
        }
        let vk = decode_ed25519_pubkey(&self.inviter_identity_pubkey_b64)?;
        let hpke_key = STANDARD
            .decode(&self.inviter_hpke_pubkey_b64)
            .map_err(|_| ProtocolError::InvalidField {
                field: "inviter_hpke_pubkey_b64",
                reason: "邀请方 HPKE 公钥 Base64 解码失败".into(),
            })?;
        if hpke_key.len() != 32 {
            return Err(ProtocolError::InvalidField {
                field: "inviter_hpke_pubkey_b64",
                reason: "邀请方 HPKE X25519 公钥必须为 32 字节".into(),
            });
        }
        validate_opaque_id(&self.inviter_device_id, "inviter_device_id")?;
        let expected_fp = derive_identity_fingerprint(&vk.to_bytes());
        if self.identity_fingerprint != expected_fp {
            return Err(ProtocolError::FingerprintMismatch);
        }
        if self.expires_at_ms <= self.issued_at_ms {
            return Err(ProtocolError::InvalidField {
                field: "expires_at_ms",
                reason: "邀请到期时间必须晚于签发时间".into(),
            });
        }
        // 确保内嵌临时信箱路由与邀请人设备归属一致
        if self.temp_inbox_routes.payload.owner_device_id != self.inviter_device_id {
            return Err(ProtocolError::InvalidField {
                field: "temp_inbox_routes",
                reason: "临时邀请路由设备 ID 与邀请人设备 ID 不一致".into(),
            });
        }
        self.temp_inbox_routes
            .payload
            .validate(allow_insecure_localhost)?;
        Ok(vk)
    }

    fn canonical_signing_bytes(&self) -> Result<Vec<u8>, ProtocolError> {
        let json = serde_json::to_vec(self).map_err(|e| {
            ProtocolError::Encoding(format!("序列化 ContactInvitePayload 失败: {e}"))
        })?;
        let mut out = Vec::with_capacity(DOMAIN_CONTACT_INVITE.len() + json.len());
        out.extend_from_slice(DOMAIN_CONTACT_INVITE);
        out.extend_from_slice(&json);
        Ok(out)
    }
}

/// 经邀请人身份密钥签名的加友二维码/口令结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedContactInvite {
    pub payload: ContactInvitePayload,
    pub signature_b64: String,
}

impl SignedContactInvite {
    pub fn sign(
        payload: ContactInvitePayload,
        signing_key: &SigningKey,
        allow_insecure_localhost: bool,
    ) -> Result<Self, ProtocolError> {
        let vk = payload.validate(allow_insecure_localhost)?;
        if vk.to_bytes() != signing_key.verifying_key().to_bytes() {
            return Err(ProtocolError::InvalidSignature(
                "签发私钥与 inviter_identity_pubkey_b64 不一致".into(),
            ));
        }
        let msg = payload.canonical_signing_bytes()?;
        let sig = signing_key.sign(&msg);
        Ok(Self {
            payload,
            signature_b64: STANDARD.encode(sig.to_bytes()),
        })
    }

    /// 编码为 `weiyi:v1:invite:<base64url>` 字符串用于二维码展示或口令粘贴。
    pub fn encode_invite_code(&self) -> Result<String, ProtocolError> {
        let json = serde_json::to_vec(self).map_err(|e| {
            ProtocolError::Encoding(format!("序列化 SignedContactInvite 失败: {e}"))
        })?;
        Ok(format!(
            "{INVITE_CODE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(json)
        ))
    }

    /// 仅校验格式、签名、指纹与内嵌签名路由（不强制校验是否过期，便于离线识别“已过期邀请”并提示对方刷新）。
    pub fn decode_unexpired_checked(
        code: &str,
        now_ms: u64,
        allow_insecure_localhost: bool,
    ) -> Result<Self, ProtocolError> {
        let invite = Self::decode_and_verify_signature(code, allow_insecure_localhost)?;
        if now_ms >= invite.payload.expires_at_ms {
            return Err(ProtocolError::EnvelopeExpired {
                expires_at_ms: invite.payload.expires_at_ms,
                now_ms,
            });
        }
        invite.payload.temp_inbox_routes.verify(
            &decode_ed25519_pubkey(&invite.payload.inviter_identity_pubkey_b64)?.to_bytes(),
            0,
            now_ms,
            allow_insecure_localhost,
        )?;
        Ok(invite)
    }

    /// 解码并校验邀请口令前缀与 Ed25519 签名（拒绝任何外部 HTTP/HTTPS URL）。
    pub fn decode_and_verify_signature(
        code: &str,
        allow_insecure_localhost: bool,
    ) -> Result<Self, ProtocolError> {
        let trimmed = code.trim();
        let Some(encoded) = trimmed.strip_prefix(INVITE_CODE_PREFIX) else {
            return Err(ProtocolError::InvalidField {
                field: "invite_code",
                reason: format!(
                    "仅支持以 `{INVITE_CODE_PREFIX}` 开头的 OpenChat 邀请口令，严禁打开外部链接"
                ),
            });
        };
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| ProtocolError::InvalidField {
                field: "invite_code",
                reason: "邀请口令 Base64Url 解码失败".into(),
            })?;
        let invite: Self = serde_json::from_slice(&bytes)
            .map_err(|e| ProtocolError::Encoding(format!("邀请口令 JSON 解析失败: {e}")))?;

        let vk = invite.payload.validate(allow_insecure_localhost)?;
        let sig_bytes = STANDARD
            .decode(&invite.signature_b64)
            .map_err(|_| ProtocolError::InvalidSignature("邀请签名 Base64 无效".into()))?;
        let sig = Signature::from_slice(&sig_bytes)
            .map_err(|e| ProtocolError::InvalidSignature(format!("邀请签名格式非法: {e}")))?;
        let msg = invite.payload.canonical_signing_bytes()?;
        vk.verify(&msg, &sig)
            .map_err(|_| ProtocolError::InvalidSignature("邀请 Ed25519 验签失败".into()))?;

        // 同时验证内嵌临时节点路由的签名归属（时间检查由调用方决定）
        let route_sig_bytes = STANDARD
            .decode(&invite.payload.temp_inbox_routes.signature_b64)
            .map_err(|_| ProtocolError::InvalidSignature("内嵌路由签名 Base64 无效".into()))?;
        let route_sig = Signature::from_slice(&route_sig_bytes)
            .map_err(|e| ProtocolError::InvalidSignature(format!("内嵌路由签名格式非法: {e}")))?;
        let route_vk = decode_ed25519_pubkey(
            &invite
                .payload
                .temp_inbox_routes
                .payload
                .owner_identity_pubkey_b64,
        )?;
        if route_vk.to_bytes() != vk.to_bytes() {
            return Err(ProtocolError::InvalidSignature(
                "内嵌临时节点路由的公钥与邀请人不一致".into(),
            ));
        }
        let route_msg = invite
            .payload
            .temp_inbox_routes
            .payload
            .canonical_signing_bytes()?;
        vk.verify(&route_msg, &route_sig)
            .map_err(|_| ProtocolError::InvalidSignature("内嵌临时节点路由验签失败".into()))?;

        Ok(invite)
    }
}
