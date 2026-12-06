//! RFC 9180 HPKE helpers for the first-contact handshake.
//!
//! The invite carries only the inviter's public key.  Request/accept payloads
//! keep their routing and MLS material inside an authenticated HPKE envelope;
//! there is deliberately no plaintext compatibility path.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hpke_rs::hpke_types::{AeadAlgorithm, KdfAlgorithm, KemAlgorithm};
use hpke_rs::rustcrypto::HpkeRustCrypto;
use hpke_rs::{Hpke, HpkePublicKey, Mode};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::e2e::{ContactVerifyAccept, ContactVerifyRequest};
use crate::error::ProtocolError;
use crate::identity::SignedRelayRouteList;

const INFO_PREFIX: &[u8] = b"weiyi-contact-hpke-v1\0";
const REQUEST_ROLE: &[u8] = b"request";
const ACCEPT_ROLE: &[u8] = b"accept";

fn hpke() -> Hpke<HpkeRustCrypto> {
    Hpke::new(
        Mode::Base,
        KemAlgorithm::DhKem25519,
        KdfAlgorithm::HkdfSha256,
        AeadAlgorithm::ChaCha20Poly1305,
    )
}

fn context_bytes(role: &[u8], invite_id: &str) -> (Vec<u8>, Vec<u8>) {
    let mut info = Vec::with_capacity(INFO_PREFIX.len() + role.len() + invite_id.len());
    info.extend_from_slice(INFO_PREFIX);
    info.extend_from_slice(role);
    info.extend_from_slice(invite_id.as_bytes());
    (info.clone(), info)
}

fn decode_key(value: &str, field: &'static str) -> Result<Vec<u8>, ProtocolError> {
    let bytes = STANDARD
        .decode(value)
        .map_err(|_| ProtocolError::InvalidField {
            field,
            reason: "HPKE 密钥 Base64 解码失败".into(),
        })?;
    if bytes.len() != 32 {
        return Err(ProtocolError::InvalidField {
            field,
            reason: "HPKE X25519 密钥必须为 32 字节".into(),
        });
    }
    Ok(bytes)
}

/// Generate a contact HPKE seed and its RFC 9180 X25519 public key.
pub fn generate_contact_encryption_keypair() -> Result<(Vec<u8>, String), ProtocolError> {
    let mut seed = vec![0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let pair = hpke()
        .derive_key_pair(&seed)
        .map_err(|e| ProtocolError::Encoding(format!("生成联系人 HPKE 密钥失败: {e}")))?;
    Ok((seed, STANDARD.encode(pair.public_key().as_slice())))
}

/// Plaintext carried only inside a contact request HPKE envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactVerifyRequestSensitive {
    pub requester_display_name: String,
    pub key_package_b64: String,
    pub relay_routes: SignedRelayRouteList,
}

/// Plaintext carried only inside a contact accept HPKE envelope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactVerifyAcceptSensitive {
    pub accepter_display_name: String,
    pub mls_welcome_b64: String,
    pub ratchet_tree_b64: Option<String>,
    pub relay_routes: SignedRelayRouteList,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HpkeEnvelope {
    version: u8,
    enc_b64: String,
    ciphertext_b64: String,
}

fn seal(
    role: &[u8],
    invite_id: &str,
    recipient_public_b64: &str,
    plaintext: &[u8],
) -> Result<String, ProtocolError> {
    let recipient = HpkePublicKey::new(decode_key(
        recipient_public_b64,
        "recipient_hpke_pubkey_b64",
    )?);
    let (info, aad) = context_bytes(role, invite_id);
    let (enc, ciphertext) = hpke()
        .seal(&recipient, &info, &aad, plaintext, None, None, None)
        .map_err(|e| ProtocolError::Encoding(format!("加友握手 HPKE 加密失败: {e}")))?;
    serde_json::to_string(&HpkeEnvelope {
        version: 1,
        enc_b64: STANDARD.encode(enc),
        ciphertext_b64: STANDARD.encode(ciphertext),
    })
    .map_err(|e| ProtocolError::Encoding(format!("序列化加友握手密文失败: {e}")))
}

fn open(
    role: &[u8],
    invite_id: &str,
    private_seed: &[u8],
    envelope_b64: &str,
) -> Result<Vec<u8>, ProtocolError> {
    if private_seed.len() != 32 {
        return Err(ProtocolError::InvalidField {
            field: "contact_hpke_secret",
            reason: "本地联系人 HPKE 密钥材料长度非法".into(),
        });
    }
    let envelope: HpkeEnvelope = serde_json::from_str(envelope_b64)
        .map_err(|e| ProtocolError::Encoding(format!("加友握手 HPKE 信封解析失败: {e}")))?;
    if envelope.version != 1 {
        return Err(ProtocolError::UnsupportedVersion(envelope.version));
    }
    let enc = STANDARD
        .decode(envelope.enc_b64)
        .map_err(|_| ProtocolError::Encoding("加友握手 HPKE 封装密钥 Base64 无效".into()))?;
    let ciphertext = STANDARD
        .decode(envelope.ciphertext_b64)
        .map_err(|_| ProtocolError::Encoding("加友握手 HPKE 密文 Base64 无效".into()))?;
    let pair = hpke()
        .derive_key_pair(private_seed)
        .map_err(|e| ProtocolError::Encoding(format!("恢复联系人 HPKE 密钥失败: {e}")))?;
    let (info, aad) = context_bytes(role, invite_id);
    hpke()
        .open(
            &enc,
            pair.private_key(),
            &info,
            &aad,
            &ciphertext,
            None,
            None,
            None,
        )
        .map_err(|e| ProtocolError::Encoding(format!("加友握手 HPKE 解密失败: {e}")))
}

pub fn encrypt_contact_request_sensitive(
    recipient_public_b64: &str,
    invite_id: &str,
    sensitive: &ContactVerifyRequestSensitive,
) -> Result<String, ProtocolError> {
    let bytes = serde_json::to_vec(sensitive)
        .map_err(|e| ProtocolError::Encoding(format!("序列化加友请求敏感载荷失败: {e}")))?;
    seal(REQUEST_ROLE, invite_id, recipient_public_b64, &bytes)
}

pub fn decrypt_contact_request_sensitive(
    private_seed: &[u8],
    request: &ContactVerifyRequest,
) -> Result<ContactVerifyRequestSensitive, ProtocolError> {
    let bytes = open(
        REQUEST_ROLE,
        &request.invite_id,
        private_seed,
        &request.encrypted_payload_b64,
    )?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ProtocolError::Encoding(format!("加友请求敏感载荷解析失败: {e}")))
}

pub fn encrypt_contact_accept_sensitive(
    recipient_public_b64: &str,
    invite_id: &str,
    sensitive: &ContactVerifyAcceptSensitive,
) -> Result<String, ProtocolError> {
    let bytes = serde_json::to_vec(sensitive)
        .map_err(|e| ProtocolError::Encoding(format!("序列化加友确认敏感载荷失败: {e}")))?;
    seal(ACCEPT_ROLE, invite_id, recipient_public_b64, &bytes)
}

pub fn decrypt_contact_accept_sensitive(
    private_seed: &[u8],
    accept: &ContactVerifyAccept,
) -> Result<ContactVerifyAcceptSensitive, ProtocolError> {
    let bytes = open(
        ACCEPT_ROLE,
        &accept.invite_id,
        private_seed,
        &accept.encrypted_payload_b64,
    )?;
    serde_json::from_slice(&bytes)
        .map_err(|e| ProtocolError::Encoding(format!("加友确认敏感载荷解析失败: {e}")))
}
