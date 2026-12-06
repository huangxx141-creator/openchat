//! OpenChat 客户端统一领域核心门面（`WeiYiClient`）。
//!
//! 本模块组织了单聊、20 人群聊、身份与加友、双驿站收发同步、崩溃安全原子事务与
//! 签名节点路由更新的完整实现。所有私钥、OpenMLS 状态与聊天明文均封闭在 SQLCipher 加密域内。

pub mod contacts;
pub mod groups;
pub mod messaging;
mod provision;
pub mod sync;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::SigningKey;
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;
use weiyi_protocol::{
    derive_identity_fingerprint, format_safety_fingerprint, generate_contact_encryption_keypair,
    validate_opaque_id, validate_relay_base_url, ContactTrustState, ConversationKind,
    InnerBusinessPayload, InnerEnvelope, InviteState, MemberRole, MemberState,
    MessageDeliveryState, RelayEndpointDescriptor, RelayRoutePayload, RelayRouteUpdatePayload,
    ReplicaDeliveryState, RouteUpdateScope, SignedRelayRouteList, MAX_DISPLAY_NAME_CHARS,
    MAX_ENVELOPE_TTL_MS, PROTOCOL_VERSION,
};
use zeroize::Zeroizing;

use crate::clock::{CoreClock, SystemClock};
use crate::error::{CoreError, CoreResult};
use crate::mls::{encrypt_application_message, load_mls_group, MlsCredentialBundle};
use crate::models::{CoreEvent, IdentityView, LocalRelayConfig, PrivacySettings, RelayStatusView};
use crate::storage::{Failpoint, KeystoreSecurityLevel, MasterKeyProvider, SqlCipherDb};
use crate::transport::{HttpRelayTransport, RelayTransport};

/// 客户端初始化配置。
#[derive(Debug, Clone)]
pub struct WeiYiClientConfig {
    pub db_path: PathBuf,
    /// 生产环境必须为 `false`（强制 `https://`）；仅本地测试允许 `http://127.0.0.1` / `localhost`。
    pub allow_insecure_localhost: bool,
    /// 可选附加受信任 TLS 根证书 PEM（用于自托管自签证书联调）。
    pub extra_ca_pem: Option<Vec<u8>>,
}

impl WeiYiClientConfig {
    pub fn new(db_path: impl Into<PathBuf>, allow_insecure_localhost: bool) -> Self {
        Self {
            db_path: db_path.into(),
            allow_insecure_localhost,
            extra_ca_pem: None,
        }
    }
}

/// 本机身份敏感信息（仅在核心内部按需加载，严禁暴露给 UI/FFI 或打印到日志）。
pub(crate) struct LocalIdentityRecord {
    pub identity_id: String,
    pub device_id: String,
    pub display_name: String,
    pub signing_key: SigningKey,
    pub pubkey_b64: String,
    pub fingerprint: String,
    pub route_version: u64,
    pub created_at_ms: u64,
    pub contact_hpke_secret: Zeroizing<Vec<u8>>,
    pub contact_hpke_pubkey_b64: String,
}

impl LocalIdentityRecord {
    pub fn pubkey_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn mls_identity_bytes(&self) -> Vec<u8> {
        format!("{}:{}", self.identity_id, self.device_id).into_bytes()
    }

    pub fn to_public_view(&self, level: KeystoreSecurityLevel) -> IdentityView {
        IdentityView {
            identity_id: self.identity_id.clone(),
            device_id: self.device_id.clone(),
            display_name: self.display_name.clone(),
            identity_pubkey_b64: self.pubkey_b64.clone(),
            identity_fingerprint: self.fingerprint.clone(),
            safety_fingerprint: format_safety_fingerprint(&self.fingerprint),
            route_version: self.route_version,
            keystore_security_level: level,
            created_at_ms: self.created_at_ms,
        }
    }
}

/// OpenChat 客户端领域核心主结构。
pub struct WeiYiClient {
    pub(crate) db: SqlCipherDb,
    pub(crate) clock: Arc<dyn CoreClock>,
    pub(crate) transport: Arc<dyn RelayTransport>,
    pub(crate) allow_insecure_localhost: bool,
    pub(crate) offline: bool,
    /// Reconnecting requires one successful sync before a group can send.
    pub(crate) group_send_sync_barrier: bool,
    io_generation: u64,
    pub(crate) failpoint: Failpoint,
    pub(crate) events: VecDeque<CoreEvent>,
}

impl WeiYiClient {
    /// 使用真实 HTTP/HTTPS 传输与系统时钟打开 OpenChat 客户端核心。
    pub fn open(
        config: WeiYiClientConfig,
        key_provider: &dyn MasterKeyProvider,
    ) -> CoreResult<Self> {
        let transport = HttpRelayTransport::new(
            config.allow_insecure_localhost,
            config.extra_ca_pem.as_deref(),
        )
        .map_err(CoreError::Transport)?;
        Self::open_with_deps(
            &config.db_path,
            key_provider,
            Arc::new(SystemClock),
            Arc::new(transport),
            config.allow_insecure_localhost,
        )
    }

    /// 使用自定义时钟与传输层打开 OpenChat 客户端核心（用于测试或注入自签 TLS 客户端）。
    pub fn open_with_deps(
        db_path: impl AsRef<Path>,
        key_provider: &dyn MasterKeyProvider,
        clock: Arc<dyn CoreClock>,
        transport: Arc<dyn RelayTransport>,
        allow_insecure_localhost: bool,
    ) -> CoreResult<Self> {
        let db = SqlCipherDb::open(db_path, key_provider)?;
        Ok(Self {
            db,
            clock,
            transport,
            allow_insecure_localhost,
            offline: false,
            // A reopened database may predate a membership change made while the app was stopped.
            group_send_sync_barrier: true,
            io_generation: 0,
            failpoint: Failpoint::None,
            events: VecDeque::new(),
        })
    }

    /// 安全关闭 SQLCipher 数据库连接（执行 WAL checkpoint 并释放文件锁）。
    pub fn close(self) -> CoreResult<()> {
        self.db.close()
    }

    /// 返回当前 SQLCipher 引擎版本号。
    pub fn cipher_version(&self) -> &str {
        self.db.cipher_version()
    }

    /// 返回当前时间（毫秒 UTC）。
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// 设置或取消离线模式。
    pub fn set_offline_mode(&mut self, offline: bool) {
        if offline != self.offline {
            self.interrupt_io();
        }
        self.offline = offline;
    }

    /// In-flight responses from a previous session or relay configuration are not applied.
    pub fn interrupt_io(&mut self) {
        self.io_generation = self.io_generation.wrapping_add(1);
        self.group_send_sync_barrier = true;
    }
    pub fn io_generation(&self) -> u64 {
        self.io_generation
    }

    /// 查询当前是否处于离线模式。
    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// 设置受控故障注入点（仅供自动化崩溃与空间不足测试使用）。
    pub fn set_failpoint(&mut self, failpoint: Failpoint) {
        self.failpoint = failpoint;
    }

    /// 查询当前故障注入点。
    pub fn failpoint(&self) -> Failpoint {
        self.failpoint
    }

    /// 非阻塞拉取最多 `max_events` 条脱敏领域事件。
    pub fn poll_events(&mut self, max_events: usize) -> Vec<CoreEvent> {
        let n = max_events.min(self.events.len());
        self.events.drain(..n).collect()
    }

    pub(crate) fn push_event(&mut self, ev: CoreEvent) {
        const MAX_EVENT_QUEUE: usize = 512;
        if self.events.len() >= MAX_EVENT_QUEUE {
            self.events.pop_front();
        }
        self.events.push_back(ev);
    }

    /// 获取当前本机公开身份视图（若尚未创建则返回 `None`；绝不含私钥）。
    pub fn get_identity(&self) -> CoreResult<Option<IdentityView>> {
        let rec = load_local_identity_opt(self.db.conn())?;
        Ok(rec.map(|r| r.to_public_view(self.db.security_level())))
    }

    /// 本地创建账号身份密钥（Ed25519）与设备凭据（不要求手机号或通讯录）。
    pub fn create_identity(&mut self, display_name: &str) -> CoreResult<IdentityView> {
        let trimmed = display_name.trim();
        let chars = trimmed.chars().count();
        if chars == 0 || chars > MAX_DISPLAY_NAME_CHARS {
            return Err(CoreError::InvalidState(format!(
                "昵称长度必须在 1..={MAX_DISPLAY_NAME_CHARS} 字符之间"
            )));
        }
        if load_local_identity_opt(self.db.conn())?.is_some() {
            return Err(CoreError::InvalidState(
                "本机身份已存在，不可重复创建".into(),
            ));
        }

        let mut secret = [0u8; 32];
        rand::rng().fill_bytes(&mut secret);
        let signing_key = SigningKey::from_bytes(&secret);
        let pubkey = signing_key.verifying_key().to_bytes();
        let pubkey_b64 = STANDARD.encode(pubkey);
        let (contact_hpke_secret, contact_hpke_pubkey_b64) = generate_contact_encryption_keypair()?;
        let fingerprint = derive_identity_fingerprint(&pubkey);
        let identity_id = format!("id_{}", &fingerprint[..24]);
        let device_id = new_opaque_id("dev");
        let now_ms = self.now_ms();

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO identity (
                id, identity_id, device_id, display_name, ed25519_secret_hex,
                ed25519_pubkey_b64, contact_hpke_secret_hex, contact_hpke_pubkey_b64,
                identity_fingerprint, route_version, created_at_ms
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9)",
            params![
                &identity_id,
                &device_id,
                trimmed,
                hex::encode(secret),
                &pubkey_b64,
                hex::encode(&contact_hpke_secret),
                &contact_hpke_pubkey_b64,
                &fingerprint,
                now_ms as i64,
            ],
        )?;
        let mls_identity = format!("{identity_id}:{device_id}").into_bytes();
        let bundle =
            MlsCredentialBundle::from_raw_ed25519_and_store(&tx, mls_identity, secret, pubkey)?;
        tx.execute(
            "INSERT INTO devices (device_id, identity_id, mls_sig_pubkey_b64, platform, created_at_ms)
             VALUES (?1, ?2, ?3, 'android', ?4)",
            params![
                &device_id,
                &identity_id,
                STANDARD.encode(bundle.signer.public()),
                now_ms as i64,
            ],
        )?;
        tx.commit()?;

        let rec = load_local_identity(self.db.conn())?;
        Ok(rec.to_public_view(self.db.security_level()))
    }

    /// 修改本机显示昵称。
    pub fn update_display_name(&mut self, display_name: &str) -> CoreResult<IdentityView> {
        let trimmed = display_name.trim();
        let chars = trimmed.chars().count();
        if chars == 0 || chars > MAX_DISPLAY_NAME_CHARS {
            return Err(CoreError::InvalidState(format!(
                "昵称长度必须在 1..={MAX_DISPLAY_NAME_CHARS} 字符之间"
            )));
        }
        let _ = load_local_identity(self.db.conn())?;
        self.db.conn().execute(
            "UPDATE identity SET display_name = ?1 WHERE id = 1",
            params![trimmed],
        )?;
        let rec = load_local_identity(self.db.conn())?;
        Ok(rec.to_public_view(self.db.security_level()))
    }

    /// 新增或更新一个本机收件驿站配置（支持完全自托管 HTTPS 节点，无官方默认节点依赖）。
    pub fn upsert_relay(&mut self, cfg: LocalRelayConfig) -> CoreResult<RelayStatusView> {
        self.store_provisioned_relay(cfg, Vec::new())
    }

    fn store_provisioned_relay(
        &mut self,
        cfg: LocalRelayConfig,
        grants: Vec<(crate::models::TempInviteRelayConfig, u64)>,
    ) -> CoreResult<RelayStatusView> {
        validate_opaque_id(&cfg.relay_id, "relay_id")?;
        validate_relay_base_url(&cfg.base_url, self.allow_insecure_localhost)?;
        validate_opaque_id(&cfg.mailbox_handle, "mailbox_handle")?;
        if cfg.read_token.trim().is_empty()
            || cfg.ack_token.trim().is_empty()
            || cfg.contact_write_token.trim().is_empty()
        {
            return Err(CoreError::InvalidState(
                "驿站配置必须包含 read_token、ack_token 与 contact_write_token".into(),
            ));
        }
        let tx = self.db.conn_mut().transaction()?;
        tx.execute(
            "INSERT INTO local_relays (
                relay_id, base_url, mailbox_handle, read_token, ack_token,
                contact_write_token, group_write_token, group_receipt_write_token,
                priority, is_default_recommended, enabled
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(relay_id) DO UPDATE SET
                base_url = excluded.base_url,
                mailbox_handle = excluded.mailbox_handle,
                read_token = excluded.read_token,
                ack_token = excluded.ack_token,
                contact_write_token = excluded.contact_write_token,
                group_write_token = excluded.group_write_token,
                group_receipt_write_token = excluded.group_receipt_write_token,
                priority = excluded.priority,
                is_default_recommended = excluded.is_default_recommended,
                enabled = excluded.enabled",
            params![
                &cfg.relay_id,
                cfg.base_url.trim(),
                &cfg.mailbox_handle,
                &cfg.read_token,
                &cfg.ack_token,
                &cfg.contact_write_token,
                &cfg.group_write_token,
                &cfg.group_receipt_write_token,
                cfg.priority as i64,
                if cfg.is_default_recommended {
                    1i64
                } else {
                    0i64
                },
                if cfg.enabled { 1i64 } else { 0i64 },
            ],
        )?;
        for (grant, ttl) in grants {
            let json =
                serde_json::to_string(&grant).map_err(|e| CoreError::Codec(e.to_string()))?;
            tx.execute("INSERT OR IGNORE INTO invite_grants(relay_id,base_url,mailbox_handle,expires_at_ms,grant_json) VALUES (?1,?2,?3,?4,?5)",
                params![grant.relay_id, grant.base_url, grant.mailbox_handle, ttl as i64, json])?;
        }
        tx.commit()?;
        self.interrupt_io();
        self.get_relay_status(&cfg.relay_id)?
            .ok_or_else(|| CoreError::NotFound(cfg.relay_id))
    }

    /// 按 `relay_id` 读取完整驿站配置（供核心内部与 FFI 部分更新保留原有令牌使用，严禁回传令牌给 UI）。
    pub fn get_local_relay_config(&self, relay_id: &str) -> CoreResult<Option<LocalRelayConfig>> {
        self.db
            .conn()
            .query_row(
                "SELECT relay_id, base_url, mailbox_handle, read_token, ack_token,
                        contact_write_token, group_write_token, group_receipt_write_token,
                        priority, is_default_recommended, enabled
                 FROM local_relays WHERE relay_id = ?1",
                params![relay_id],
                |row| {
                    Ok(LocalRelayConfig {
                        relay_id: row.get(0)?,
                        base_url: row.get(1)?,
                        mailbox_handle: row.get(2)?,
                        read_token: row.get(3)?,
                        ack_token: row.get(4)?,
                        contact_write_token: row.get(5)?,
                        group_write_token: row.get(6)?,
                        group_receipt_write_token: row.get(7)?,
                        priority: row.get::<_, i64>(8)? as u8,
                        is_default_recommended: row.get::<_, i64>(9)? != 0,
                        enabled: row.get::<_, i64>(10)? != 0,
                    })
                },
            )
            .optional()
            .map_err(CoreError::Db)
    }

    /// 仅切换既有驿站的启用/停用状态，完整保留数据库中已有真实能力令牌。
    pub fn set_relay_enabled(
        &mut self,
        relay_id: &str,
        enabled: bool,
    ) -> CoreResult<RelayStatusView> {
        let affected = self.db.conn().execute(
            "UPDATE local_relays SET enabled = ?1 WHERE relay_id = ?2",
            params![if enabled { 1i64 } else { 0i64 }, relay_id],
        )?;
        if affected == 0 {
            return Err(CoreError::NotFound(format!("未找到驿站: {relay_id}")));
        }
        self.interrupt_io();
        self.get_relay_status(relay_id)?
            .ok_or_else(|| CoreError::NotFound(relay_id.to_string()))
    }

    /// 移除指定驿站配置（支持清空全部内置推荐节点，纯自托管运行）。
    pub fn remove_relay(&mut self, relay_id: &str) -> CoreResult<bool> {
        self.interrupt_io();
        let affected = self.db.conn().execute(
            "DELETE FROM local_relays WHERE relay_id = ?1",
            params![relay_id],
        )?;
        Ok(affected > 0)
    }

    /// 清空全部标记为默认推荐的驿站（用于验证零官方节点独立运行）。
    pub fn clear_default_recommended_relays(&mut self) -> CoreResult<usize> {
        self.interrupt_io();
        let affected = self.db.conn().execute(
            "DELETE FROM local_relays WHERE is_default_recommended = 1",
            [],
        )?;
        Ok(affected)
    }

    /// 列出本机配置的全部驿站脱敏状态视图。
    pub fn list_relays(&self) -> CoreResult<Vec<RelayStatusView>> {
        let mut stmt = self.db.conn().prepare(
            "SELECT relay_id, base_url, mailbox_handle, priority, is_default_recommended,
                    enabled, last_healthy, last_checked_ms, last_error
             FROM local_relays
             ORDER BY priority ASC, relay_id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(RelayStatusView {
                relay_id: row.get(0)?,
                base_url: row.get(1)?,
                mailbox_handle: row.get(2)?,
                priority: row.get::<_, i64>(3)? as u8,
                is_default_recommended: row.get::<_, i64>(4)? != 0,
                enabled: row.get::<_, i64>(5)? != 0,
                last_healthy: row.get::<_, Option<i64>>(6)?.map(|v| v != 0),
                last_checked_ms: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                last_error: row.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub(crate) fn get_relay_status(&self, relay_id: &str) -> CoreResult<Option<RelayStatusView>> {
        self.db
            .conn()
            .query_row(
                "SELECT relay_id, base_url, mailbox_handle, priority, is_default_recommended,
                        enabled, last_healthy, last_checked_ms, last_error
                 FROM local_relays WHERE relay_id = ?1",
                params![relay_id],
                |row| {
                    Ok(RelayStatusView {
                        relay_id: row.get(0)?,
                        base_url: row.get(1)?,
                        mailbox_handle: row.get(2)?,
                        priority: row.get::<_, i64>(3)? as u8,
                        is_default_recommended: row.get::<_, i64>(4)? != 0,
                        enabled: row.get::<_, i64>(5)? != 0,
                        last_healthy: row.get::<_, Option<i64>>(6)?.map(|v| v != 0),
                        last_checked_ms: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                        last_error: row.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(CoreError::Db)
    }

    pub(crate) fn load_enabled_relays(&self) -> CoreResult<Vec<LocalRelayConfig>> {
        load_enabled_relays_from_conn(self.db.conn())
    }

    /// 对一个或全部启用驿站执行 `GET /v1/health` 自检，更新健康状态与单站降级事件。
    pub fn check_relay_health(
        &mut self,
        relay_id: Option<&str>,
    ) -> CoreResult<Vec<RelayStatusView>> {
        sync::SyncSlot::Inline(self).health(relay_id)
    }
    pub fn health_shared(client: &std::sync::Mutex<Self>, generation:u64, relay_id: Option<&str>) -> CoreResult<Vec<RelayStatusView>> {
        sync::SyncSlot::shared(client,generation)?.health(relay_id)
    }
}
impl sync::SyncSlot<'_> {
    fn health(&mut self, relay_id: Option<&str>) -> CoreResult<Vec<RelayStatusView>> {
        let relays = self.load_enabled_relays()?;
        let now_ms = self.now_ms();
        let mut healthy_cnt = 0usize;
        let mut total_cnt = 0usize;
        let mut checked_ids = Vec::new();

        for r in &relays {
            if let Some(target) = relay_id {
                if r.relay_id != target {
                    continue;
                }
            }
            total_cnt += 1;
            checked_ids.push(r.relay_id.clone());
            if self.offline {
                self.db.conn().execute(
                    "UPDATE local_relays SET last_healthy = 0, last_checked_ms = ?1, last_error = ?2 WHERE relay_id = ?3",
                    params![now_ms as i64, "客户端处于离线模式", &r.relay_id],
                )?;
                continue;
            }
            match self.network(|t| t.get_health(&r.base_url))? {
                Ok(h) => {
                    let ok = matches!(
                        h.status,
                        weiyi_protocol::HealthStatus::Ok | weiyi_protocol::HealthStatus::Degraded
                    ) && h.clock_health == weiyi_protocol::ClockHealth::Healthy;
                    if ok {
                        healthy_cnt += 1;
                    }
                    let err_msg = if ok {
                        None
                    } else {
                        Some(format!("节点状态异常: {:?}/{:?}", h.status, h.clock_health))
                    };
                    self.db.conn().execute(
                        "UPDATE local_relays SET last_healthy = ?1, last_checked_ms = ?2, last_error = ?3 WHERE relay_id = ?4",
                        params![if ok { 1i64 } else { 0i64 }, now_ms as i64, err_msg, &r.relay_id],
                    )?;
                }
                Err(e) => {
                    self.db.conn().execute(
                        "UPDATE local_relays SET last_healthy = 0, last_checked_ms = ?1, last_error = ?2 WHERE relay_id = ?3",
                        params![now_ms as i64, e.to_string(), &r.relay_id],
                    )?;
                }
            }
        }

        let degraded_single = total_cnt >= 2 && healthy_cnt > 0 && healthy_cnt < total_cnt;
        for id in checked_ids {
            if let Some(st) = self.get_relay_status(&id)? {
                self.push_event(CoreEvent::RelayHealthChanged {
                    relay_id: id,
                    healthy: st.last_healthy.unwrap_or(false),
                    degraded_single_relay: degraded_single,
                });
            }
        }
        self.list_relays()
    }

}
impl WeiYiClient {
    /// 签发我方最新收件节点路由列表（自动单调递增 `route_version`，支持 contact / group / group_receipt）。
    #[allow(dead_code)]
    pub(crate) fn mint_signed_self_routes(
        &mut self,
        route_kind: &str,
        ttl_ms: u64,
    ) -> CoreResult<SignedRelayRouteList> {
        let relays = self.load_enabled_relays()?;
        if relays.is_empty() {
            return Err(CoreError::InvalidState(
                "尚未配置任何可用收件驿站，请先添加至少一个自托管 HTTPS 驿站".into(),
            ));
        }
        let now_ms = self.now_ms();
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let signed = mint_signed_self_routes_in_tx(
            &tx,
            &relays,
            route_kind,
            now_ms,
            ttl_ms,
            self.allow_insecure_localhost,
        )?;
        tx.commit()?;
        Ok(signed)
    }

    /// 向所有已验证联系人与活跃群组经既有加密会话发布最新签名收件节点列表更新。
    pub fn publish_relay_route_update(&mut self) -> CoreResult<u64> {
        let relays = self.load_enabled_relays()?;
        if relays.is_empty() {
            return Err(CoreError::InvalidState("尚未配置任何可用收件驿站".into()));
        }
        let now_ms = self.now_ms();
        let expires_at_ms = now_ms.saturating_add(MAX_ENVELOPE_TTL_MS);

        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let me = load_local_identity(&tx)?;
        let bundle = load_mls_bundle(&tx, &me)?;

        // 统一递增一次 route_version 并签发单聊路由、群收件路由、群回执路由
        let new_version = me.route_version.saturating_add(1);
        tx.execute(
            "UPDATE identity SET route_version = ?1 WHERE id = 1",
            params![new_version as i64],
        )?;

        let direct_routes = sign_routes_with_version(
            &me,
            &relays,
            "direct",
            new_version,
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;
        let group_routes = sign_routes_with_version(
            &me,
            &relays,
            "group",
            new_version,
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;
        let receipt_routes = sign_routes_with_version(
            &me,
            &relays,
            "group_receipt",
            new_version,
            now_ms,
            30 * MAX_ENVELOPE_TTL_MS,
            self.allow_insecure_localhost,
        )?;

        // 1. 向所有未拉黑、未指纹变更的已验证单聊联系人发送加密路由更新
        let mut direct_convs = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT c.conversation_id, c.mls_group_id_b64, ct.identity_id, ct.device_id
                 FROM conversations c
                 JOIN contacts ct ON c.peer_identity_id = ct.identity_id
                 WHERE c.kind = 'direct' AND ct.trust_state = 'verified'",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?;
            for r in rows {
                direct_convs.push(r?);
            }
        }
        for (conv_id, mls_gid_b64, peer_id, peer_dev) in direct_convs {
            let gid_bytes = STANDARD
                .decode(&mls_gid_b64)
                .map_err(|e| CoreError::Codec(e.to_string()))?;
            let mut mls_group = load_mls_group(&tx, &gid_bytes)?;
            let inner = InnerEnvelope::new(InnerBusinessPayload::RelayRouteUpdate(
                RelayRouteUpdatePayload {
                    scope: RouteUpdateScope::DirectConversation {
                        conversation_id: conv_id.clone(),
                    },
                    signed_routes: direct_routes.clone(),
                    receipt_routes: None,
                },
            ));
            let inner_bytes =
                serde_json::to_vec(&inner).map_err(|e| CoreError::Codec(e.to_string()))?;
            let (mls_ct, _) =
                encrypt_application_message(&tx, &mut mls_group, &bundle, &inner_bytes)?;
            let container = weiyi_protocol::CiphertextContainer::MlsApplication {
                group_id_hint_b64: mls_gid_b64,
                mls_message_b64: STANDARD.encode(mls_ct),
            };
            let blob =
                serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;
            if let Some(peer_routes) = load_peer_routes(&tx, &peer_id, &peer_dev, "direct")? {
                enqueue_outbox_for_routes(
                    &tx,
                    None,
                    &conv_id,
                    "mls_application",
                    Some(&peer_id),
                    &peer_dev,
                    &peer_routes,
                    false,
                    &blob,
                    expires_at_ms,
                    now_ms,
                )?;
            }
        }

        // 2. 向所有我仍处于活跃状态的群发送加密路由更新
        let mut active_groups = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT g.group_id, g.conversation_id, c.mls_group_id_b64
                 FROM groups g
                 JOIN conversations c ON g.conversation_id = c.conversation_id
                 WHERE g.local_member_state = 'active'",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for r in rows {
                active_groups.push(r?);
            }
        }
        for (group_id, conv_id, mls_gid_b64) in active_groups {
            let gid_bytes = STANDARD
                .decode(&mls_gid_b64)
                .map_err(|e| CoreError::Codec(e.to_string()))?;
            let mut mls_group = load_mls_group(&tx, &gid_bytes)?;
            let inner = InnerEnvelope::new(InnerBusinessPayload::RelayRouteUpdate(
                RelayRouteUpdatePayload {
                    scope: RouteUpdateScope::GroupConversation {
                        group_id: group_id.clone(),
                    },
                    signed_routes: group_routes.clone(),
                    receipt_routes: Some(receipt_routes.clone()),
                },
            ));
            let inner_bytes =
                serde_json::to_vec(&inner).map_err(|e| CoreError::Codec(e.to_string()))?;
            let (mls_ct, _) =
                encrypt_application_message(&tx, &mut mls_group, &bundle, &inner_bytes)?;
            let container = weiyi_protocol::CiphertextContainer::MlsApplication {
                group_id_hint_b64: mls_gid_b64,
                mls_message_b64: STANDARD.encode(mls_ct),
            };
            let blob =
                serde_json::to_vec(&container).map_err(|e| CoreError::Codec(e.to_string()))?;

            let members = load_active_group_members(&tx, &group_id)?;
            for (mem_id, mem_dev) in members {
                if mem_dev == me.device_id {
                    continue;
                }
                if let Some(peer_routes) = load_peer_routes(&tx, &mem_id, &mem_dev, "group")? {
                    enqueue_outbox_for_routes(
                        &tx,
                        None,
                        &conv_id,
                        "mls_application",
                        Some(&mem_id),
                        &mem_dev,
                        &peer_routes,
                        false,
                        &blob,
                        expires_at_ms,
                        now_ms,
                    )?;
                }
            }
        }

        tx.commit()?;
        Ok(new_version)
    }

    /// 读取本机隐私设置。
    pub fn get_privacy_settings(&self) -> CoreResult<PrivacySettings> {
        self.db
            .conn()
            .query_row(
                "SELECT screenshot_shield_enabled, hide_notification_preview FROM privacy_settings WHERE id = 1",
                [],
                |row| {
                    Ok(PrivacySettings {
                        screenshot_shield_enabled: row.get::<_, i64>(0)? != 0,
                        hide_notification_preview: row.get::<_, i64>(1)? != 0,
                    })
                },
            )
            .map_err(CoreError::Db)
    }

    /// 更新本机隐私设置。
    pub fn update_privacy_settings(
        &mut self,
        settings: PrivacySettings,
    ) -> CoreResult<PrivacySettings> {
        self.db.conn().execute(
            "UPDATE privacy_settings
             SET screenshot_shield_enabled = ?1, hide_notification_preview = ?2
             WHERE id = 1",
            params![
                if settings.screenshot_shield_enabled {
                    1i64
                } else {
                    0i64
                },
                if settings.hide_notification_preview {
                    1i64
                } else {
                    0i64
                },
            ],
        )?;
        self.get_privacy_settings()
    }
}

// =========================================================================
// 内部共享工具函数（供 contacts / groups / messaging / sync 复用）
// =========================================================================

pub(crate) fn new_opaque_id(prefix: &str) -> String {
    let raw = Uuid::new_v4().simple().to_string();
    format!("{prefix}_{raw}")
}

pub(crate) fn load_local_identity_opt(
    conn: &Connection,
) -> CoreResult<Option<LocalIdentityRecord>> {
    let row: Option<(
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
        i64,
        i64,
    )> = conn
        .query_row(
            "SELECT identity_id, device_id, display_name, ed25519_secret_hex,
                    ed25519_pubkey_b64, contact_hpke_secret_hex, contact_hpke_pubkey_b64,
                    identity_fingerprint, route_version, created_at_ms
             FROM identity WHERE id = 1",
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((
            identity_id,
            device_id,
            display_name,
            secret_hex,
            pubkey_b64,
            contact_hpke_secret_hex,
            contact_hpke_pubkey_b64,
            fingerprint,
            route_version,
            created_at_ms,
        )) => {
            let raw = hex::decode(secret_hex).map_err(|e| CoreError::Codec(e.to_string()))?;
            let arr: [u8; 32] = raw
                .try_into()
                .map_err(|_| CoreError::Codec("本地 Ed25519 私钥字节长度异常".into()))?;
            let signing_key = SigningKey::from_bytes(&arr);
            let (contact_hpke_secret, contact_hpke_pubkey_b64) =
                match (contact_hpke_secret_hex, contact_hpke_pubkey_b64) {
                    (Some(secret_hex), Some(public_b64)) => {
                        let secret =
                            hex::decode(secret_hex).map_err(|e| CoreError::Codec(e.to_string()))?;
                        if secret.len() != 32 {
                            return Err(CoreError::Codec(
                                "本地联系人 HPKE 私钥材料长度异常".into(),
                            ));
                        }
                        (Zeroizing::new(secret), public_b64)
                    }
                    _ => {
                        let (secret, public_b64) = generate_contact_encryption_keypair()?;
                        conn.execute(
                            "UPDATE identity SET contact_hpke_secret_hex = ?1,
                             contact_hpke_pubkey_b64 = ?2 WHERE id = 1",
                            params![hex::encode(&secret), &public_b64],
                        )?;
                        (Zeroizing::new(secret), public_b64)
                    }
                };
            Ok(Some(LocalIdentityRecord {
                identity_id,
                device_id,
                display_name,
                signing_key,
                pubkey_b64,
                fingerprint,
                route_version: route_version as u64,
                created_at_ms: created_at_ms as u64,
                contact_hpke_secret,
                contact_hpke_pubkey_b64,
            }))
        }
    }
}

pub(crate) fn load_local_identity(conn: &Connection) -> CoreResult<LocalIdentityRecord> {
    load_local_identity_opt(conn)?.ok_or_else(|| CoreError::InvalidState("请先创建本机身份".into()))
}

pub(crate) fn load_mls_bundle(
    conn: &Connection,
    me: &LocalIdentityRecord,
) -> CoreResult<MlsCredentialBundle> {
    MlsCredentialBundle::load(conn, me.mls_identity_bytes(), &me.pubkey_bytes())
}

pub(crate) fn load_enabled_relays_from_conn(
    conn: &Connection,
) -> CoreResult<Vec<LocalRelayConfig>> {
    let mut stmt = conn.prepare(
        "SELECT relay_id, base_url, mailbox_handle, read_token, ack_token,
                contact_write_token, group_write_token, group_receipt_write_token,
                priority, is_default_recommended, enabled
         FROM local_relays
         WHERE enabled = 1
         ORDER BY priority ASC, relay_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(LocalRelayConfig {
            relay_id: row.get(0)?,
            base_url: row.get(1)?,
            mailbox_handle: row.get(2)?,
            read_token: row.get(3)?,
            ack_token: row.get(4)?,
            contact_write_token: row.get(5)?,
            group_write_token: row.get(6)?,
            group_receipt_write_token: row.get(7)?,
            priority: row.get::<_, i64>(8)? as u8,
            is_default_recommended: row.get::<_, i64>(9)? != 0,
            enabled: row.get::<_, i64>(10)? != 0,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

pub(crate) fn sign_routes_with_version(
    me: &LocalIdentityRecord,
    relays: &[LocalRelayConfig],
    route_kind: &str,
    route_version: u64,
    now_ms: u64,
    ttl_ms: u64,
    allow_insecure_localhost: bool,
) -> CoreResult<SignedRelayRouteList> {
    let descriptors: Vec<RelayEndpointDescriptor> = relays
        .iter()
        .filter_map(|r| {
            let write_token = match route_kind {
                "group" => r.group_write_token.clone()?,
                "group_receipt" => r.group_receipt_write_token.clone()?,
                "direct" => r.contact_write_token.clone(),
                _ => return None,
            };
            Some(RelayEndpointDescriptor {
                relay_id: r.relay_id.clone(),
                base_url: r.base_url.clone(),
                mailbox_handle: r.mailbox_handle.clone(),
                write_token,
                priority: r.priority,
            })
        })
        .collect();

    let payload = RelayRoutePayload {
        version: PROTOCOL_VERSION,
        owner_identity_pubkey_b64: me.pubkey_b64.clone(),
        owner_device_id: me.device_id.clone(),
        route_version,
        issued_at_ms: now_ms,
        expires_at_ms: now_ms.saturating_add(ttl_ms.max(60_000)),
        relays: descriptors,
    };
    Ok(SignedRelayRouteList::sign(
        payload,
        &me.signing_key,
        allow_insecure_localhost,
    )?)
}

pub(crate) fn mint_signed_self_routes_in_tx(
    conn: &Connection,
    relays: &[LocalRelayConfig],
    route_kind: &str,
    now_ms: u64,
    ttl_ms: u64,
    allow_insecure_localhost: bool,
) -> CoreResult<SignedRelayRouteList> {
    let me = load_local_identity(conn)?;
    let new_ver = me.route_version.saturating_add(1);
    conn.execute(
        "UPDATE identity SET route_version = ?1 WHERE id = 1",
        params![new_ver as i64],
    )?;
    sign_routes_with_version(
        &me,
        relays,
        route_kind,
        new_ver,
        now_ms,
        ttl_ms,
        allow_insecure_localhost,
    )
}

/// 校验并持久化对方签名节点路由更新（严格拒绝旧版本回滚与伪造签名）。
pub(crate) fn verify_and_store_peer_routes(
    conn: &Connection,
    owner_identity_id: &str,
    expected_pubkey: &[u8; 32],
    route_kind: &str,
    routes: &SignedRelayRouteList,
    now_ms: u64,
    allow_insecure_localhost: bool,
) -> CoreResult<()> {
    let owner_device_id = &routes.payload.owner_device_id;
    let last_version: u64 = conn
        .query_row(
            "SELECT route_version FROM signed_relay_routes
             WHERE owner_identity_id = ?1 AND owner_device_id = ?2 AND route_kind = ?3",
            params![owner_identity_id, owner_device_id, route_kind],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .map(|v| v as u64)
        .unwrap_or(0);

    routes.verify(
        expected_pubkey,
        last_version,
        now_ms,
        allow_insecure_localhost,
    )?;

    let json = serde_json::to_string(routes).map_err(|e| CoreError::Codec(e.to_string()))?;
    conn.execute(
        "INSERT INTO signed_relay_routes (
            owner_identity_id, owner_device_id, route_kind, route_version,
            expires_at_ms, signed_route_json, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(owner_identity_id, owner_device_id, route_kind) DO UPDATE SET
            route_version = excluded.route_version,
            expires_at_ms = excluded.expires_at_ms,
            signed_route_json = excluded.signed_route_json,
            updated_at_ms = excluded.updated_at_ms",
        params![
            owner_identity_id,
            owner_device_id,
            route_kind,
            routes.payload.route_version as i64,
            routes.payload.expires_at_ms as i64,
            json,
            now_ms as i64,
        ],
    )?;
    Ok(())
}

/// 读取已缓存的对端签名收件路由列表。
pub(crate) fn load_peer_routes(
    conn: &Connection,
    owner_identity_id: &str,
    owner_device_id: &str,
    route_kind: &str,
) -> CoreResult<Option<SignedRelayRouteList>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT signed_route_json FROM signed_relay_routes
             WHERE owner_identity_id = ?1 AND owner_device_id = ?2 AND route_kind = ?3",
            params![owner_identity_id, owner_device_id, route_kind],
            |r| r.get(0),
        )
        .optional()?;
    match json {
        Some(s) => Ok(Some(
            serde_json::from_str(&s).map_err(|e| CoreError::Codec(e.to_string()))?,
        )),
        None => Ok(None),
    }
}

/// 将一份已加密密文按目标设备的所有收件驿站（例如 N1 + N2 双副本）写入 Outbox。
///
/// 关键不变量：发往同一目标设备的双驿站副本共享同一个 `delivery_id`，
/// 收件端无论先从哪一站拉到，另一站重复副本都能在 `inbox_dedup` 精准去重，不重复推进 MLS。
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_outbox_for_routes(
    conn: &Connection,
    message_id: Option<&str>,
    conversation_id: &str,
    frame_kind: &str,
    target_identity_id: Option<&str>,
    target_device_id: &str,
    routes: &SignedRelayRouteList,
    is_receipt_route: bool,
    ciphertext_blob: &[u8],
    expires_at_ms: u64,
    now_ms: u64,
) -> CoreResult<String> {
    let delivery_id = new_opaque_id("dlv");
    enqueue_outbox_with_delivery_id(
        conn,
        &delivery_id,
        message_id,
        conversation_id,
        frame_kind,
        target_identity_id,
        target_device_id,
        &routes.payload.relays,
        is_receipt_route,
        ciphertext_blob,
        expires_at_ms,
        now_ms,
    )?;
    Ok(delivery_id)
}

/// Persist an encrypted group frame while its recipient has no usable group
/// route yet. The parked row is intentionally not tied to a relay; once a
/// verified route update arrives, sync materializes it with the same
/// delivery_id, ciphertext, and fixed expiry.
#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_route_pending_outbox(
    conn: &Connection,
    message_id: Option<&str>,
    conversation_id: &str,
    frame_kind: &str,
    target_identity_id: Option<&str>,
    target_device_id: &str,
    is_receipt_route: bool,
    ciphertext_blob: &[u8],
    expires_at_ms: u64,
    now_ms: u64,
) -> CoreResult<String> {
    let delivery_id = new_opaque_id("dlv");
    let outbox_id = new_opaque_id("obx");
    conn.execute(
        "INSERT INTO outbox (
            outbox_id, delivery_id, message_id, conversation_id, frame_kind,
            target_identity_id, target_device_id, relay_id, relay_base_url,
            mailbox_handle, write_token, is_receipt_route, ciphertext_blob,
            expires_at_ms, status, attempts, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '', '', '', '', ?8, ?9, ?10,
                   'route_pending', 0, ?11, ?11)",
        params![
            outbox_id,
            delivery_id,
            message_id,
            conversation_id,
            frame_kind,
            target_identity_id,
            target_device_id,
            if is_receipt_route { 1i64 } else { 0i64 },
            ciphertext_blob,
            expires_at_ms as i64,
            now_ms as i64,
        ],
    )?;
    Ok(delivery_id)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn enqueue_outbox_with_delivery_id(
    conn: &Connection,
    delivery_id: &str,
    message_id: Option<&str>,
    conversation_id: &str,
    frame_kind: &str,
    target_identity_id: Option<&str>,
    target_device_id: &str,
    relays: &[RelayEndpointDescriptor],
    is_receipt_route: bool,
    ciphertext_blob: &[u8],
    expires_at_ms: u64,
    now_ms: u64,
) -> CoreResult<()> {
    for r in relays {
        let outbox_id = new_opaque_id("obx");
        conn.execute(
            "INSERT INTO outbox (
                outbox_id, delivery_id, message_id, conversation_id, frame_kind,
                target_identity_id, target_device_id, relay_id, relay_base_url,
                mailbox_handle, write_token, is_receipt_route, ciphertext_blob,
                expires_at_ms, status, attempts, created_at_ms, updated_at_ms
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, 'pending', 0, ?15, ?15
             )",
            params![
                outbox_id,
                delivery_id,
                message_id,
                conversation_id,
                frame_kind,
                target_identity_id,
                target_device_id,
                &r.relay_id,
                &r.base_url,
                &r.mailbox_handle,
                &r.write_token,
                if is_receipt_route { 1i64 } else { 0i64 },
                ciphertext_blob,
                expires_at_ms as i64,
                now_ms as i64,
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn load_active_group_members(
    conn: &Connection,
    group_id: &str,
) -> CoreResult<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT identity_id, device_id FROM group_members
         WHERE group_id = ?1 AND state IN ('active', 'leave_pending')
         ORDER BY identity_id ASC",
    )?;
    let rows = stmt.query_map(params![group_id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

pub(crate) fn insert_system_event_message(
    conn: &Connection,
    conversation_id: &str,
    conversation_kind: ConversationKind,
    epoch: u64,
    body: &str,
    now_ms: u64,
) -> CoreResult<String> {
    let msg_id = new_opaque_id("sys");
    let expires_at_ms = now_ms.saturating_add(MAX_ENVELOPE_TTL_MS);
    conn.execute(
        "INSERT INTO messages (
            message_id, conversation_id, conversation_kind, sender_identity_id,
            sender_device_id, sender_display_name, is_outgoing, is_system,
            epoch, body, delivery_state, expires_at_ms, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, 'system', 'system', '系统', 0, 1, ?4, ?5, 'device_delivered', ?6, ?7, ?7)",
        params![
            &msg_id,
            conversation_id,
            conv_kind_to_str(conversation_kind),
            epoch as i64,
            body,
            expires_at_ms as i64,
            now_ms as i64,
        ],
    )?;
    conn.execute(
        "UPDATE conversations
         SET last_message_preview = ?1, last_sender_name = '', last_activity_ms = MAX(last_activity_ms, ?2)
         WHERE conversation_id = ?3",
        params![truncate_preview(body), now_ms as i64, conversation_id],
    )?;
    Ok(msg_id)
}

pub(crate) fn truncate_preview(body: &str) -> String {
    let single_line = body.replace('\n', " ");
    let mut out = String::new();
    for (idx, ch) in single_line.chars().enumerate() {
        if idx >= 48 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

pub(crate) fn conv_kind_to_str(k: ConversationKind) -> &'static str {
    match k {
        ConversationKind::Direct => "direct",
        ConversationKind::Group => "group",
    }
}

pub(crate) fn str_to_conv_kind(s: &str) -> ConversationKind {
    match s {
        "group" => ConversationKind::Group,
        _ => ConversationKind::Direct,
    }
}

pub(crate) fn delivery_state_to_str(s: MessageDeliveryState) -> &'static str {
    match s {
        MessageDeliveryState::Pending => "pending",
        MessageDeliveryState::RelayAccepted => "relay_accepted",
        MessageDeliveryState::DeviceDelivered => "device_delivered",
        MessageDeliveryState::RetryableFailure => "retryable_failure",
        MessageDeliveryState::ExpiredUnconfirmed => "expired_unconfirmed",
        MessageDeliveryState::StorageFull => "storage_full",
    }
}

pub(crate) fn str_to_delivery_state(s: &str) -> MessageDeliveryState {
    match s {
        "relay_accepted" => MessageDeliveryState::RelayAccepted,
        "device_delivered" => MessageDeliveryState::DeviceDelivered,
        "retryable_failure" => MessageDeliveryState::RetryableFailure,
        "expired_unconfirmed" => MessageDeliveryState::ExpiredUnconfirmed,
        "storage_full" => MessageDeliveryState::StorageFull,
        _ => MessageDeliveryState::Pending,
    }
}

pub(crate) fn replica_state_to_str(s: ReplicaDeliveryState) -> &'static str {
    match s {
        ReplicaDeliveryState::Pending => "pending",
        ReplicaDeliveryState::RelayAccepted => "relay_accepted",
        ReplicaDeliveryState::DeviceDelivered => "device_delivered",
        ReplicaDeliveryState::RetryableFailure => "retryable_failure",
        ReplicaDeliveryState::ExpiredUnconfirmed => "expired_unconfirmed",
    }
}

pub(crate) fn str_to_replica_state(s: &str) -> ReplicaDeliveryState {
    match s {
        "relay_accepted" => ReplicaDeliveryState::RelayAccepted,
        "device_delivered" => ReplicaDeliveryState::DeviceDelivered,
        "retryable_failure" => ReplicaDeliveryState::RetryableFailure,
        "expired_unconfirmed" => ReplicaDeliveryState::ExpiredUnconfirmed,
        _ => ReplicaDeliveryState::Pending,
    }
}

pub(crate) fn member_role_to_str(r: MemberRole) -> &'static str {
    match r {
        MemberRole::Owner => "owner",
        MemberRole::Member => "member",
    }
}

pub(crate) fn str_to_member_role(s: &str) -> MemberRole {
    match s {
        "owner" => MemberRole::Owner,
        _ => MemberRole::Member,
    }
}

pub(crate) fn member_state_to_str(s: MemberState) -> &'static str {
    match s {
        MemberState::Active => "active",
        MemberState::LeavePending => "leave_pending",
        MemberState::Left => "left",
        MemberState::Removed => "removed",
    }
}

pub(crate) fn str_to_member_state(s: &str) -> MemberState {
    match s {
        "leave_pending" => MemberState::LeavePending,
        "left" => MemberState::Left,
        "removed" => MemberState::Removed,
        _ => MemberState::Active,
    }
}

pub(crate) fn invite_state_to_str(s: InviteState) -> &'static str {
    match s {
        InviteState::Pending => "pending",
        InviteState::Accepted => "accepted",
        InviteState::Rejected => "rejected",
        InviteState::Cancelled => "cancelled",
        InviteState::Expired => "expired",
    }
}

pub(crate) fn str_to_invite_state(s: &str) -> InviteState {
    match s {
        "accepted" => InviteState::Accepted,
        "rejected" => InviteState::Rejected,
        "cancelled" => InviteState::Cancelled,
        "expired" => InviteState::Expired,
        _ => InviteState::Pending,
    }
}

pub(crate) fn trust_state_to_str(s: ContactTrustState) -> &'static str {
    match s {
        ContactTrustState::Verified => "verified",
        ContactTrustState::IdentityChanged => "identity_changed",
        ContactTrustState::Blocked => "blocked",
    }
}

pub(crate) fn str_to_trust_state(s: &str) -> ContactTrustState {
    match s {
        "identity_changed" => ContactTrustState::IdentityChanged,
        "blocked" => ContactTrustState::Blocked,
        _ => ContactTrustState::Verified,
    }
}
