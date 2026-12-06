//! 三权分离的能力令牌（Read / Write / Ack）、密钥轮换、撤销表与副本清理凭据绑定。
//!
//! 安全原则：
//! - 读（`Read`）、写（`Write`，细分联系/群/群回执/临时邀请限额）、清理（`Ack`）严格分离，不可混用。
//! - 所有能力令牌均绑定特定 `relay_id` 与 `mailbox_handle`；`Read` 与 `Ack` 还强制绑定 `device_id`。
//! - 清理副本时必须同时提供收件方的 `Ack` 能力令牌与该节点该副本专属的 `ack_token`，防止跨节点/跨设备/跨副本复用。

use std::collections::{HashMap, HashSet};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::constants::{
    CAPABILITY_TOKEN_PREFIX, DEFAULT_CLOCK_SKEW_TOLERANCE_MS, PROTOCOL_VERSION,
    REPLICA_ACK_TOKEN_PREFIX,
};
use crate::error::ProtocolError;
use crate::wire::validate_opaque_id;

type HmacSha256 = Hmac<Sha256>;

/// 写能力令牌细分授权类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WriteGrantKind {
    /// 已验证单聊联系人写权限。
    Contact,
    /// 群成员向群收件信箱投递的写权限（绑定群上下文摘要，不得用于未授权私信）。
    Group { group_binding_hash: String },
    /// 群内定向“已保存回执”写权限（仅允许向原发送者设备群回执信箱投递回执，严禁用于普通私信）。
    GroupReceipt { group_binding_hash: String },
    /// 加友前临时邀请信箱限额写权限（强制单信箱最大写入封数上限）。
    TempInvite { max_envelopes: u32 },
}

/// 能力令牌权限范围（读、写、清理三权分离）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum CapabilityScope {
    /// 允许调用 `GET /v1/inbox` 读取指定信箱。
    Read,
    /// 允许调用 `POST /v1/envelopes` 向指定信箱投递不透明密文。
    Write { grant: WriteGrantKind },
    /// 允许调用 `POST /v1/receipts` 清理指定节点上该设备已持久化的副本。
    Ack,
}

/// 能力令牌声明体。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityClaims {
    pub version: u8,
    pub token_id: String,
    pub key_version: u32,
    pub relay_id: String,
    pub mailbox_handle: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub scope: CapabilityScope,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_payload_bytes: Option<usize>,
}

impl CapabilityClaims {
    /// 校验声明体结构约束（不依赖密钥与时钟）。
    pub fn validate_structure(&self) -> Result<(), ProtocolError> {
        if self.version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.version));
        }
        validate_opaque_id(&self.token_id, "token_id")?;
        validate_opaque_id(&self.relay_id, "relay_id")?;
        validate_opaque_id(&self.mailbox_handle, "mailbox_handle")?;
        if self.expires_at_ms <= self.issued_at_ms {
            return Err(ProtocolError::InvalidField {
                field: "expires_at_ms",
                reason: "令牌到期时间必须晚于签发时间".into(),
            });
        }
        match &self.scope {
            CapabilityScope::Read | CapabilityScope::Ack => {
                let device_id =
                    self.device_id
                        .as_deref()
                        .ok_or_else(|| ProtocolError::InvalidField {
                            field: "device_id",
                            reason: "Read 与 Ack 能力令牌必须绑定 device_id".into(),
                        })?;
                validate_opaque_id(device_id, "device_id")?;
            }
            CapabilityScope::Write { grant } => {
                if let Some(dev) = self.device_id.as_deref() {
                    validate_opaque_id(dev, "device_id")?;
                }
                match grant {
                    WriteGrantKind::Contact => {}
                    WriteGrantKind::Group { group_binding_hash }
                    | WriteGrantKind::GroupReceipt { group_binding_hash } => {
                        validate_opaque_id(group_binding_hash, "group_binding_hash")?;
                    }
                    WriteGrantKind::TempInvite { max_envelopes } => {
                        if *max_envelopes == 0 {
                            return Err(ProtocolError::InvalidField {
                                field: "max_envelopes",
                                reason: "临时邀请写令牌配额必须 >= 1".into(),
                            });
                        }
                    }
                }
            }
        }
        if let Some(max_bytes) = self.max_payload_bytes {
            if max_bytes == 0 {
                return Err(ProtocolError::InvalidField {
                    field: "max_payload_bytes",
                    reason: "max_payload_bytes 必须大于 0".into(),
                });
            }
        }
        Ok(())
    }
}

/// 驿站用于签发与校验能力令牌/清理凭据的对称密钥条目。
#[derive(Clone)]
pub struct RelaySigningKey {
    pub key_version: u32,
    secret: [u8; 32],
}

impl std::fmt::Debug for RelaySigningKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelaySigningKey")
            .field("key_version", &self.key_version)
            .field("secret", &"<redacted>")
            .finish()
    }
}

impl RelaySigningKey {
    pub fn new(key_version: u32, secret: [u8; 32]) -> Self {
        Self {
            key_version,
            secret,
        }
    }

    pub fn secret_bytes(&self) -> &[u8; 32] {
        &self.secret
    }
}

/// 支持平滑密钥轮换的驿站密钥环。
///
/// 轮换策略：签发新令牌始终使用 `active_version` 对应密钥；验签可按 `key_version` 查历史未退役密钥，
/// 退役旧密钥调用 `retire_version` 后即刻失效。
#[derive(Debug, Clone)]
pub struct CapabilityKeyRing {
    active_version: u32,
    keys: HashMap<u32, RelaySigningKey>,
}

impl CapabilityKeyRing {
    pub fn new(initial_key: RelaySigningKey) -> Self {
        let active_version = initial_key.key_version;
        let mut keys = HashMap::new();
        keys.insert(active_version, initial_key);
        Self {
            active_version,
            keys,
        }
    }

    /// 返回当前用于签发新令牌的活跃密钥。
    pub fn active_key(&self) -> &RelaySigningKey {
        self.keys
            .get(&self.active_version)
            .expect("active_version must always exist in CapabilityKeyRing")
    }

    /// 轮换到更高版本密钥，并保留旧密钥供过渡期验签。
    pub fn rotate(&mut self, new_key: RelaySigningKey) -> Result<(), ProtocolError> {
        if new_key.key_version <= self.active_version {
            return Err(ProtocolError::InvalidField {
                field: "key_version",
                reason: format!(
                    "新密钥版本 {} 必须严格大于当前活跃版本 {}",
                    new_key.key_version, self.active_version
                ),
            });
        }
        let ver = new_key.key_version;
        self.keys.insert(ver, new_key);
        self.active_version = ver;
        Ok(())
    }

    /// 退役指定旧版本密钥（不能退役当前活跃版本）。
    pub fn retire_version(&mut self, version: u32) -> Result<bool, ProtocolError> {
        if version == self.active_version {
            return Err(ProtocolError::InvalidField {
                field: "key_version",
                reason: "不能退役当前活跃签发密钥版本".into(),
            });
        }
        Ok(self.keys.remove(&version).is_some())
    }

    pub fn get(&self, version: u32) -> Option<&RelaySigningKey> {
        self.keys.get(&version)
    }

    pub fn active_version(&self) -> u32 {
        self.active_version
    }
}

/// 能力令牌撤销原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevocationReason {
    ManualRevoke,
    ContactBlocked,
    ContactRemoved,
    MemberRemoved,
    InviteCancelled,
    InviteConsumed,
    KeyRotated,
    DeviceCompromised,
}

/// 持久化能力令牌撤销记录（供驿站数据库与轮换审计共用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevocationEntry {
    pub token_id: String,
    pub mailbox_handle: String,
    pub revoked_at_ms: u64,
    pub expires_at_ms: u64,
    pub reason: RevocationReason,
}

/// 密钥/令牌轮换通知记录（供内部管理或客户端路由刷新记录使用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenRotationNotice {
    pub relay_id: String,
    pub mailbox_handle: String,
    pub previous_token_id: String,
    pub new_token_id: String,
    pub new_key_version: u32,
    pub rotated_at_ms: u64,
}

/// 撤销状态查询接口（由 `weiyi-relay` SQLite 存储或内存测试集实现）。
pub trait RevocationLookup {
    fn is_revoked(&self, token_id: &str) -> bool;
}

/// 空撤销表（无任何撤销记录，便于简单测试）。
#[derive(Debug, Default, Clone, Copy)]
pub struct EmptyRevocationLookup;

impl RevocationLookup for EmptyRevocationLookup {
    fn is_revoked(&self, _token_id: &str) -> bool {
        false
    }
}

/// 内存撤销存储（支持按 `expires_at_ms` 过期清理）。
#[derive(Debug, Default, Clone)]
pub struct InMemoryRevocationStore {
    entries: HashMap<String, RevocationEntry>,
}

impl InMemoryRevocationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revoke(&mut self, entry: RevocationEntry) {
        self.entries.insert(entry.token_id.clone(), entry);
    }

    pub fn purge_expired(&mut self, now_ms: u64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, e| e.expires_at_ms > now_ms);
        before - self.entries.len()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl RevocationLookup for InMemoryRevocationStore {
    fn is_revoked(&self, token_id: &str) -> bool {
        self.entries.contains_key(token_id)
    }
}

impl RevocationLookup for HashSet<String> {
    fn is_revoked(&self, token_id: &str) -> bool {
        self.contains(token_id)
    }
}

/// 从 HTTP `Authorization` 头解析 `Bearer <token>`。
pub fn parse_bearer_token(auth_header: &str) -> Result<&str, ProtocolError> {
    let trimmed = auth_header.trim();
    let Some((scheme, token)) = trimmed.split_once(' ') else {
        return Err(ProtocolError::Unauthorized(
            "Authorization 头格式错误，需使用 Bearer 方案".into(),
        ));
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(ProtocolError::Unauthorized(
            "Authorization 仅支持 Bearer 认证方案".into(),
        ));
    }
    let token = token.trim();
    if token.is_empty() {
        return Err(ProtocolError::Unauthorized("Bearer 令牌为空".into()));
    }
    Ok(token)
}

/// 使用指定驿站密钥签发紧凑编码能力令牌：`wycap1.<payload_b64url>.<sig_b64url>`。
pub fn sign_capability_token(
    claims: &CapabilityClaims,
    key: &RelaySigningKey,
) -> Result<String, ProtocolError> {
    claims.validate_structure()?;
    if claims.key_version != key.key_version {
        return Err(ProtocolError::InvalidField {
            field: "key_version",
            reason: format!(
                "声明中的 key_version={} 与签发密钥版本 {} 不一致",
                claims.key_version, key.key_version
            ),
        });
    }
    let json = serde_json::to_vec(claims)
        .map_err(|e| ProtocolError::Encoding(format!("序列化能力令牌失败: {e}")))?;
    let payload_b64 = URL_SAFE_NO_PAD.encode(json);
    let signing_input = format!("{CAPABILITY_TOKEN_PREFIX}.{payload_b64}");

    let mut mac = HmacSha256::new_from_slice(key.secret_bytes())
        .map_err(|e| ProtocolError::Encoding(format!("初始化 HMAC 失败: {e}")))?;
    mac.update(signing_input.as_bytes());
    let tag = mac.finalize().into_bytes();
    let tag_b64 = URL_SAFE_NO_PAD.encode(tag);

    Ok(format!("{signing_input}.{tag_b64}"))
}

/// 验证能力令牌的格式、密钥版本、HMAC 签名、撤销状态、有效期与 `relay_id` 绑定。
pub fn verify_capability_token(
    token: &str,
    key_ring: &CapabilityKeyRing,
    expected_relay_id: &str,
    now_ms: u64,
    revocations: &dyn RevocationLookup,
) -> Result<CapabilityClaims, ProtocolError> {
    let mut parts = token.split('.');
    let Some(prefix) = parts.next() else {
        return Err(ProtocolError::Unauthorized("令牌格式非法".into()));
    };
    let Some(payload_b64) = parts.next() else {
        return Err(ProtocolError::Unauthorized("令牌缺少声明段".into()));
    };
    let Some(sig_b64) = parts.next() else {
        return Err(ProtocolError::Unauthorized("令牌缺少签名段".into()));
    };
    if parts.next().is_some() || prefix != CAPABILITY_TOKEN_PREFIX {
        return Err(ProtocolError::Unauthorized("令牌前缀或段数非法".into()));
    }

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| ProtocolError::Unauthorized("令牌声明段 Base64 解码失败".into()))?;
    let provided_tag = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| ProtocolError::Unauthorized("令牌签名段 Base64 解码失败".into()))?;
    if provided_tag.len() != 32 {
        return Err(ProtocolError::Unauthorized("令牌签名长度非法".into()));
    }

    let claims: CapabilityClaims = serde_json::from_slice(&payload_bytes)
        .map_err(|_| ProtocolError::Unauthorized("令牌声明 JSON 解析失败".into()))?;
    claims.validate_structure()?;

    let key = key_ring.get(claims.key_version).ok_or_else(|| {
        ProtocolError::Unauthorized(format!("密钥版本 {} 不存在或已退役", claims.key_version))
    })?;

    let signing_input = format!("{prefix}.{payload_b64}");
    let mut mac = HmacSha256::new_from_slice(key.secret_bytes())
        .map_err(|e| ProtocolError::Encoding(format!("初始化 HMAC 失败: {e}")))?;
    mac.update(signing_input.as_bytes());
    let expected_tag = mac.finalize().into_bytes();

    if expected_tag.as_slice().ct_eq(&provided_tag).unwrap_u8() != 1 {
        return Err(ProtocolError::Unauthorized("能力令牌签名校验失败".into()));
    }

    if revocations.is_revoked(&claims.token_id) {
        return Err(ProtocolError::TokenRevoked(claims.token_id));
    }

    if claims.relay_id != expected_relay_id {
        return Err(ProtocolError::ForbiddenScope(
            "能力令牌绑定的 relay_id 与当前驿站不匹配".into(),
        ));
    }

    if now_ms >= claims.expires_at_ms {
        return Err(ProtocolError::TokenExpired {
            expires_at_ms: claims.expires_at_ms,
            now_ms,
        });
    }

    if claims.issued_at_ms > now_ms.saturating_add(DEFAULT_CLOCK_SKEW_TOLERANCE_MS) {
        return Err(ProtocolError::Unauthorized(
            "能力令牌签发时间超前当前时钟容忍窗口".into(),
        ));
    }

    Ok(claims)
}

/// 校验令牌是否具备 `Read` 范围，并可选比对目标信箱与设备。
pub fn require_read_scope(
    claims: &CapabilityClaims,
    expected_mailbox: Option<&str>,
    expected_device_id: Option<&str>,
) -> Result<(), ProtocolError> {
    if !matches!(claims.scope, CapabilityScope::Read) {
        return Err(ProtocolError::ForbiddenScope(
            "此端点需要 Read 能力令牌".into(),
        ));
    }
    if let Some(mb) = expected_mailbox {
        if claims.mailbox_handle != mb {
            return Err(ProtocolError::ForbiddenScope(
                "Read 令牌与请求信箱不匹配".into(),
            ));
        }
    }
    if let Some(dev) = expected_device_id {
        if claims.device_id.as_deref() != Some(dev) {
            return Err(ProtocolError::ForbiddenScope(
                "Read 令牌与目标设备不匹配".into(),
            ));
        }
    }
    Ok(())
}

/// 校验令牌是否具备目标信箱的 `Write` 范围与单封体积上限，返回细分写授权类型。
pub fn require_write_scope<'a>(
    claims: &'a CapabilityClaims,
    target_mailbox: &str,
    payload_len: usize,
) -> Result<&'a WriteGrantKind, ProtocolError> {
    let CapabilityScope::Write { grant } = &claims.scope else {
        return Err(ProtocolError::ForbiddenScope(
            "此端点需要 Write 能力令牌".into(),
        ));
    };
    if claims.mailbox_handle != target_mailbox {
        return Err(ProtocolError::ForbiddenScope(
            "Write 令牌与目标信箱不匹配".into(),
        ));
    }
    if let Some(max_bytes) = claims.max_payload_bytes {
        if payload_len > max_bytes {
            return Err(ProtocolError::PayloadTooLarge {
                actual: payload_len,
                max: max_bytes,
            });
        }
    }
    Ok(grant)
}

/// 校验令牌是否具备目标节点、信箱与设备的 `Ack`（清理）权限。
pub fn require_ack_scope(
    claims: &CapabilityClaims,
    expected_relay_id: &str,
    expected_mailbox: &str,
    expected_device_id: Option<&str>,
) -> Result<(), ProtocolError> {
    if !matches!(claims.scope, CapabilityScope::Ack) {
        return Err(ProtocolError::ForbiddenScope(
            "清理端点仅接受 Ack 能力令牌".into(),
        ));
    }
    if claims.relay_id != expected_relay_id {
        return Err(ProtocolError::ForbiddenScope(
            "Ack 令牌不可跨驿站节点使用".into(),
        ));
    }
    if claims.mailbox_handle != expected_mailbox {
        return Err(ProtocolError::ForbiddenScope(
            "Ack 令牌与目标信箱不匹配".into(),
        ));
    }
    if let Some(dev) = expected_device_id {
        if claims.device_id.as_deref() != Some(dev) {
            return Err(ProtocolError::ForbiddenScope(
                "Ack 令牌不可跨设备复用".into(),
            ));
        }
    }
    Ok(())
}

fn replica_ack_mac_input(
    relay_id: &str,
    mailbox_handle: &str,
    delivery_id: &str,
    payload_sha256_hex: &str,
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(
        16 + relay_id.len() + mailbox_handle.len() + delivery_id.len() + payload_sha256_hex.len(),
    );
    buf.extend_from_slice(b"weiyi-replica-ack-v1\0");
    buf.extend_from_slice(relay_id.as_bytes());
    buf.push(0);
    buf.extend_from_slice(mailbox_handle.as_bytes());
    buf.push(0);
    buf.extend_from_slice(delivery_id.as_bytes());
    buf.push(0);
    buf.extend_from_slice(payload_sha256_hex.as_bytes());
    buf
}

/// 为“本节点 + 本信箱 + 本 delivery_id + 本密文摘要”签发专属副本清理凭据 `ack_token`。
///
/// 该凭据无法跨节点、跨信箱或跨投递副本复用，且在调用 `POST /v1/receipts` 时
/// 仍必须与收件方设备绑定的 `CapabilityScope::Ack` Bearer 令牌成对校验。
pub fn mint_replica_ack_token(
    key: &RelaySigningKey,
    relay_id: &str,
    mailbox_handle: &str,
    delivery_id: &str,
    payload_sha256_hex: &str,
) -> String {
    let input = replica_ack_mac_input(relay_id, mailbox_handle, delivery_id, payload_sha256_hex);
    let mut mac = HmacSha256::new_from_slice(key.secret_bytes()).expect("HMAC accepts 32-byte key");
    mac.update(&input);
    let tag = mac.finalize().into_bytes();
    let tag_b64 = URL_SAFE_NO_PAD.encode(tag);
    format!("{REPLICA_ACK_TOKEN_PREFIX}.{}.{tag_b64}", key.key_version)
}

/// 校验 `ack_token` 是否严格匹配当前 `(relay_id, mailbox_handle, delivery_id, payload_sha256_hex)`。
pub fn verify_replica_ack_token(
    ack_token: &str,
    key_ring: &CapabilityKeyRing,
    relay_id: &str,
    mailbox_handle: &str,
    delivery_id: &str,
    payload_sha256_hex: &str,
) -> Result<(), ProtocolError> {
    let mut parts = ack_token.split('.');
    let Some(prefix) = parts.next() else {
        return Err(ProtocolError::ForbiddenScope("ack_token 格式非法".into()));
    };
    let Some(ver_str) = parts.next() else {
        return Err(ProtocolError::ForbiddenScope(
            "ack_token 缺少密钥版本".into(),
        ));
    };
    let Some(tag_b64) = parts.next() else {
        return Err(ProtocolError::ForbiddenScope("ack_token 缺少校验码".into()));
    };
    if parts.next().is_some() || prefix != REPLICA_ACK_TOKEN_PREFIX {
        return Err(ProtocolError::ForbiddenScope("ack_token 前缀非法".into()));
    }

    let key_version: u32 = ver_str
        .parse()
        .map_err(|_| ProtocolError::ForbiddenScope("ack_token 版本号非法".into()))?;
    let key = key_ring
        .get(key_version)
        .ok_or_else(|| ProtocolError::ForbiddenScope("ack_token 对应密钥版本不可用".into()))?;
    let provided_tag = URL_SAFE_NO_PAD
        .decode(tag_b64)
        .map_err(|_| ProtocolError::ForbiddenScope("ack_token 编码非法".into()))?;
    if provided_tag.len() != 32 {
        return Err(ProtocolError::ForbiddenScope("ack_token 长度非法".into()));
    }

    let input = replica_ack_mac_input(relay_id, mailbox_handle, delivery_id, payload_sha256_hex);
    let mut mac = HmacSha256::new_from_slice(key.secret_bytes()).expect("HMAC accepts 32-byte key");
    mac.update(&input);
    let expected_tag = mac.finalize().into_bytes();

    if expected_tag.as_slice().ct_eq(&provided_tag).unwrap_u8() != 1 {
        return Err(ProtocolError::ForbiddenScope(
            "ack_token 与本节点本副本绑定校验失败".into(),
        ));
    }

    Ok(())
}
