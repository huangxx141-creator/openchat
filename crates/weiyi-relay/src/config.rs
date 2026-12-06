//! 驿站配置定义、环境变量覆盖、密钥环加载与边界合法性校验。

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use weiyi_protocol::capability::{CapabilityKeyRing, RelaySigningKey};
use weiyi_protocol::constants::{
    DEFAULT_INBOX_LIMIT, DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES, DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS,
    DEFAULT_TEMP_INVITE_MAX_PAYLOAD_BYTES, MAX_ENVELOPE_TTL_MS, MAX_INBOX_LIMIT,
};
use weiyi_protocol::wire::validate_opaque_id;

/// 配置解析或校验错误。
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("读取配置文件失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("解析 TOML 配置失败: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("配置项非法: {0}")]
    Invalid(String),
}

/// TLS 证书来源配置（支持 PEM 文件路径与测试用内存 PEM）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TlsConfig {
    Files {
        cert_path: PathBuf,
        key_path: PathBuf,
    },
    PemBytes {
        cert_pem: Vec<u8>,
        key_pem: Vec<u8>,
    },
}

/// 单个版本化签名密钥条目（用于能力令牌与副本 `ack_token`）。
#[derive(Clone, Serialize, Deserialize)]
pub struct SigningKeyConfig {
    pub key_version: u32,
    pub secret_hex: String,
}

impl std::fmt::Debug for SigningKeyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SigningKeyConfig")
            .field("key_version", &self.key_version)
            .field("secret_hex", &"<redacted>")
            .finish()
    }
}

/// 驿站配额、时钟窗口、分页与限流配置项。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RelayLimits {
    /// 单封密文最大字节数（默认 256 KiB，与 `weiyi-protocol` 同步）。
    pub max_envelope_bytes: usize,
    /// 临时邀请信箱单封最大字节数（默认 64 KiB）。
    pub temp_invite_max_payload_bytes: usize,
    /// 单信箱最大未到期消息条数。
    pub max_mailbox_messages: usize,
    /// 单信箱最大未到期总字节数。
    pub max_mailbox_bytes: u64,
    /// 临时邀请信箱写入硬上限封顶（若令牌自身 `max_envelopes` 更小，取更小值）。
    pub max_invite_writes_cap: u32,
    /// 节点队列总密文字节高水位（触发后拒收新单，绝不挤掉已承诺未到期旧信）。
    pub max_total_storage_bytes: u64,
    /// 节点队列总未到期信封数上限。
    pub max_total_envelopes: usize,
    /// 单封最长保留毫秒数，严禁超过 7 天硬上限 `MAX_ENVELOPE_TTL_MS`。
    pub max_retention_ms: u64,
    /// 允许信封宣称到期时间超出 `now + 7d` 的最大时钟偏差窗口（毫秒，默认 15 分钟）。
    pub max_future_expiry_skew_ms: u64,
    /// `GET /v1/inbox` 默认分页大小。
    pub default_page_limit: u32,
    /// `GET /v1/inbox` 单次最大分页大小。
    pub max_page_limit: u32,
    /// 限流统计窗口长度（秒）。
    pub rate_limit_window_secs: u64,
    /// 单桶每窗口最大投递（POST /v1/envelopes）次数。
    pub rate_limit_post_per_window: u32,
    /// 单桶每窗口最大拉取（GET /v1/inbox）次数。
    pub rate_limit_get_per_window: u32,
    /// 单桶每窗口最大清理（POST /v1/receipts）次数。
    pub rate_limit_receipt_per_window: u32,
    /// 触发存储高水位拒收时建议客户端退避重试秒数。
    pub quota_retry_after_secs: u64,
    /// 后台过期回收扫描间隔（毫秒）。
    pub reclaim_interval_ms: u64,
}

impl Default for RelayLimits {
    fn default() -> Self {
        Self {
            max_envelope_bytes: DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES,
            temp_invite_max_payload_bytes: DEFAULT_TEMP_INVITE_MAX_PAYLOAD_BYTES,
            max_mailbox_messages: 1_000,
            max_mailbox_bytes: 16 * 1024 * 1024,
            max_invite_writes_cap: 16,
            max_total_storage_bytes: 256 * 1024 * 1024,
            max_total_envelopes: 100_000,
            max_retention_ms: MAX_ENVELOPE_TTL_MS,
            max_future_expiry_skew_ms: DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS,
            default_page_limit: DEFAULT_INBOX_LIMIT,
            max_page_limit: MAX_INBOX_LIMIT,
            rate_limit_window_secs: 60,
            rate_limit_post_per_window: 300,
            rate_limit_get_per_window: 600,
            rate_limit_receipt_per_window: 600,
            quota_retry_after_secs: 30,
            reclaim_interval_ms: 30_000,
        }
    }
}

/// 独立驿站完整运行配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayConfig {
    /// 驿站唯一节点标识（需符合不透明 ID 规则，长度 8..=128，如 `relay-n1-primary`）。
    pub relay_id: String,
    /// 监听地址（例如 `0.0.0.0:8443` 或测试用 `127.0.0.1:0`）。
    pub bind_addr: SocketAddr,
    /// 独立 SQLite WAL 数据卷目录（无默认备份卷）。
    pub data_dir: PathBuf,
    /// 当前活跃签名密钥版本号（签发新令牌与新 `ack_token` 使用）。
    #[serde(default = "default_active_key_version")]
    pub active_key_version: u32,
    /// 密钥环（支持平滑轮换，保留未退役历史密钥用于过渡期验签）。
    #[serde(default)]
    pub keys: Vec<SigningKeyConfig>,
    /// 可选 TLS 配置；生产环境必须启用，测试环境可留空以回环 HTTP 启动。
    #[serde(default)]
    pub tls: Option<TlsConfig>,
    /// 各项硬限制与配额参数。
    #[serde(default)]
    pub limits: RelayLimits,
}

fn default_active_key_version() -> u32 {
    1
}

#[cfg(test)]
#[test]
fn requires_real_active_and_previous_keys() {
    let mut cfg = RelayConfig::for_test("relay-key-test", std::env::temp_dir());
    cfg.keys.clear();
    assert!(cfg.validate().is_err());
    cfg.keys.push(SigningKeyConfig {key_version: 1, secret_hex: "00".repeat(32)});
    assert!(cfg.validate().is_err());
    cfg.active_key_version = 2;
    cfg.keys.push(SigningKeyConfig {key_version: 2, secret_hex: "4a".repeat(32)});
    assert!(cfg.validate().is_err(), "a bad previous key is still a bad key");
    cfg.keys.remove(0);
    assert!(cfg.validate().is_ok());
}

impl RelayConfig {
    /// 从 TOML 文件加载配置，并应用 `WEIYI_RELAY_*` 环境变量覆盖后执行严格校验。
    pub fn from_toml_file(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let raw = std::fs::read_to_string(path)?;
        let mut cfg: Self = toml::from_str(&raw)?;
        cfg.apply_env_overrides()?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// 构造适用于测试与 `weiyi-e2e` 多实例（N1 / N2）的快速配置，按 `relay_id` 派生独立密钥。
    pub fn for_test(relay_id: impl Into<String>, data_dir: PathBuf) -> Self {
        let relay_id = relay_id.into();
        let mut hasher = Sha256::new();
        hasher.update(b"weiyi-relay-test-key-v1:");
        hasher.update(relay_id.as_bytes());
        let secret: [u8; 32] = hasher.finalize().into();
        Self::for_test_with_key(relay_id, data_dir, RelaySigningKey::new(1, secret))
    }

    /// 使用指定初始签名密钥构造测试配置。
    pub fn for_test_with_key(
        relay_id: impl Into<String>,
        data_dir: PathBuf,
        key: RelaySigningKey,
    ) -> Self {
        Self {
            relay_id: relay_id.into(),
            bind_addr: "127.0.0.1:0".parse().expect("valid loopback addr"),
            data_dir,
            active_key_version: key.key_version,
            keys: vec![SigningKeyConfig {
                key_version: key.key_version,
                secret_hex: hex::encode(key.secret_bytes()),
            }],
            tls: None,
            limits: RelayLimits {
                reclaim_interval_ms: 200,
                ..RelayLimits::default()
            },
        }
    }

    /// 应用标准环境变量覆盖，便于容器与 systemd 注入密钥和路径。
    pub fn apply_env_overrides(&mut self) -> Result<(), ConfigError> {
        if let Ok(v) = std::env::var("WEIYI_RELAY_ID") {
            if !v.trim().is_empty() {
                self.relay_id = v.trim().to_string();
            }
        }
        if let Ok(v) = std::env::var("WEIYI_RELAY_BIND_ADDR") {
            if !v.trim().is_empty() {
                self.bind_addr = v.trim().parse().map_err(|e| {
                    ConfigError::Invalid(format!("WEIYI_RELAY_BIND_ADDR 非法: {e}"))
                })?;
            }
        }
        if let Ok(v) = std::env::var("WEIYI_RELAY_DATA_DIR") {
            if !v.trim().is_empty() {
                self.data_dir = PathBuf::from(v.trim());
            }
        }
        if let Ok(v) = std::env::var("WEIYI_RELAY_ACTIVE_KEY_VERSION") {
            if !v.trim().is_empty() {
                self.active_key_version = v.trim().parse().map_err(|e| {
                    ConfigError::Invalid(format!("WEIYI_RELAY_ACTIVE_KEY_VERSION 非法: {e}"))
                })?;
            }
        }
        if let Ok(v) = std::env::var("WEIYI_RELAY_SIGNING_KEY_HEX") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                let active = self.active_key_version;
                if let Some(existing) = self.keys.iter_mut().find(|k| k.key_version == active) {
                    existing.secret_hex = trimmed.to_string();
                } else {
                    self.keys.push(SigningKeyConfig {
                        key_version: active,
                        secret_hex: trimmed.to_string(),
                    });
                }
            }
        }
        if let Ok(v) = std::env::var("WEIYI_RELAY_PREVIOUS_KEYS") {
            for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let Some((ver_s, hex_s)) = item.split_once(':') else {
                    return Err(ConfigError::Invalid(
                        "WEIYI_RELAY_PREVIOUS_KEYS 格式须为 `version:hex,version:hex`".into(),
                    ));
                };
                let key_version: u32 = ver_s
                    .trim()
                    .parse()
                    .map_err(|e| ConfigError::Invalid(format!("历史密钥版本号非法: {e}")))?;
                if !self.keys.iter().any(|k| k.key_version == key_version) {
                    self.keys.push(SigningKeyConfig {
                        key_version,
                        secret_hex: hex_s.trim().to_string(),
                    });
                }
            }
        }
        if let (Ok(cert), Ok(key)) = (
            std::env::var("WEIYI_RELAY_TLS_CERT"),
            std::env::var("WEIYI_RELAY_TLS_KEY"),
        ) {
            if !cert.trim().is_empty() && !key.trim().is_empty() {
                self.tls = Some(TlsConfig::Files {
                    cert_path: PathBuf::from(cert.trim()),
                    key_path: PathBuf::from(key.trim()),
                });
            }
        }
        Ok(())
    }

    /// 构造协议层 `CapabilityKeyRing`（校验每个密钥为 32 字节且版本号无冲突）。
    pub fn build_key_ring(&self) -> Result<CapabilityKeyRing, ConfigError> {
        if self.keys.is_empty() {
            return Err(ConfigError::Invalid("至少需要配置一个签名密钥".into()));
        }

        let mut ordered = BTreeMap::new();
        for entry in &self.keys {
            if entry.key_version == 0 {
                return Err(ConfigError::Invalid("key_version 必须 >= 1".into()));
            }
            let raw = hex::decode(entry.secret_hex.trim()).map_err(|e| {
                ConfigError::Invalid(format!(
                    "key_version={} 的 secret_hex 不是合法十六进制: {e}",
                    entry.key_version
                ))
            })?;
            let secret: [u8; 32] = raw.try_into().map_err(|_| {
                ConfigError::Invalid(format!(
                    "key_version={} 的密钥解码后必须恰好 32 字节",
                    entry.key_version
                ))
            })?;
            if secret == [0; 32] {
                return Err(ConfigError::Invalid("密钥不能是模板占位值".into()));
            }
            if ordered
                .insert(
                    entry.key_version,
                    RelaySigningKey::new(entry.key_version, secret),
                )
                .is_some()
            {
                return Err(ConfigError::Invalid(format!(
                    "存在重复的 key_version={}",
                    entry.key_version
                )));
            }
        }

        let max_ver = *ordered.keys().next_back().expect("non-empty");
        if self.active_key_version != max_ver {
            return Err(ConfigError::Invalid(format!(
                "active_key_version={} 必须等于已配置密钥环中的最大版本号 {}",
                self.active_key_version, max_ver
            )));
        }

        let mut iter = ordered.into_values();
        let first = iter.next().expect("non-empty");
        let mut ring = CapabilityKeyRing::new(first);
        for next_key in iter {
            ring.rotate(next_key)
                .map_err(|e| ConfigError::Invalid(format!("构建密钥环失败: {e}")))?;
        }
        Ok(ring)
    }

    /// 校验全部安全边界与数值约束。
    pub fn validate(&self) -> Result<(), ConfigError> {
        validate_opaque_id(&self.relay_id, "relay_id")
            .map_err(|e| ConfigError::Invalid(e.to_string()))?;

        let _ = self.build_key_ring()?;

        if self.limits.max_envelope_bytes == 0 {
            return Err(ConfigError::Invalid("max_envelope_bytes 必须大于 0".into()));
        }
        if self.limits.temp_invite_max_payload_bytes == 0
            || self.limits.temp_invite_max_payload_bytes > self.limits.max_envelope_bytes
        {
            return Err(ConfigError::Invalid(
                "temp_invite_max_payload_bytes 必须在 (0, max_envelope_bytes] 范围内".into(),
            ));
        }
        if self.limits.max_retention_ms == 0 || self.limits.max_retention_ms > MAX_ENVELOPE_TTL_MS {
            return Err(ConfigError::Invalid(format!(
                "max_retention_ms 必须在 (0, {MAX_ENVELOPE_TTL_MS}] 范围内（7 天硬上限）"
            )));
        }
        if self.limits.default_page_limit == 0
            || self.limits.max_page_limit == 0
            || self.limits.default_page_limit > self.limits.max_page_limit
            || self.limits.max_page_limit > MAX_INBOX_LIMIT
        {
            return Err(ConfigError::Invalid(format!(
                "分页配置非法，max_page_limit 不得超过 {MAX_INBOX_LIMIT}"
            )));
        }
        if self.limits.rate_limit_window_secs == 0 {
            return Err(ConfigError::Invalid(
                "rate_limit_window_secs 必须大于 0".into(),
            ));
        }
        if self.limits.max_total_storage_bytes == 0
            || self.limits.max_mailbox_bytes == 0
            || self.limits.max_total_envelopes == 0
            || self.limits.max_mailbox_messages == 0
        {
            return Err(ConfigError::Invalid("存储配额高水位参数必须大于 0".into()));
        }
        if self.limits.reclaim_interval_ms == 0 {
            return Err(ConfigError::Invalid(
                "reclaim_interval_ms 必须大于 0".into(),
            ));
        }
        Ok(())
    }
}
