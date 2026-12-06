//! OpenChat 独立端到端验收测试脚手架（真实双 HTTPS 驿站 N1/N2 + 独立 SQLCipher + 真实 OpenMLS）。
//!
//! 本模块仅依赖各组件公开 API，严禁绕过传输、加密或存储边界：
//! - 两个真实独立运行的 `weiyi-relay::RelayServer` 实例（N1、N2），各自独立数据目录与签名密钥；
//! - 默认启用真实 `rustls` HTTPS 自签测试 CA，客户端严格设置 `allow_insecure_localhost = false`；
//! - 每位测试用户拥有独立 SQLCipher 数据库文件、独立 32 字节随机密钥、独立 Ed25519 身份与 OpenMLS 状态；
//! - 通过 `RelayClockAdapter` 让双驿站与全部客户端共享同一可推进单调时钟，以精确复现 7 天硬边界。

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tempfile::TempDir;
use weiyi_core::{
    CoreClock, HttpRelayTransport, KeystoreSecurityLevel, LocalRelayConfig, RelayTransport,
    SqlCipherKey, StaticMasterKeyProvider, TempInviteRelayConfig, TransportError, WeiYiClient,
};
use weiyi_protocol::{
    CapabilityClaims, CapabilityScope, CiphertextContainer, DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES,
    GetInboxQuery, GetInboxResponse, HealthResponse, InboxItem, MAX_ENVELOPE_TTL_MS,
    PROTOCOL_VERSION, PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest,
    PostReceiptResponse, RelaySigningKey, WriteGrantKind, sign_capability_token,
};
use weiyi_relay::{
    Clock, MockClock, RelayConfig, RelayHandle, RelayLimits, RelayServer, TlsConfig,
};

/// 默认基准时间（2026 年有效 Unix 毫秒时间戳，落在协议时钟健康窗口内）。
pub const BASE_TIME_MS: u64 = 1_780_000_000_000;

/// 适配 `weiyi_relay::MockClock` 到 `weiyi_core::CoreClock`，使双驿站与全部客户端共享同一可控时钟。
#[derive(Debug, Clone)]
pub struct RelayClockAdapter(pub Arc<MockClock>);

impl CoreClock for RelayClockAdapter {
    fn now_ms(&self) -> u64 {
        self.0.now_ms()
    }
}

/// 测试用自签 HTTPS 证书（覆盖 `127.0.0.1` 与 `localhost`）。
#[derive(Clone)]
pub struct TlsFixture {
    pub cert_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
}

impl TlsFixture {
    pub fn generate() -> Self {
        let certified = rcgen::generate_simple_self_signed(vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
        ])
        .expect("生成测试 HTTPS 自签证书失败");
        Self {
            cert_pem: certified.cert.pem().into_bytes(),
            key_pem: certified.key_pair.serialize_pem().into_bytes(),
        }
    }
}

/// 独立用户夹具（持有独立 SQLCipher DB 文件、独立随机密钥、独立身份与活跃客户端实例）。
pub struct UserFixture {
    pub name: String,
    pub db_path: PathBuf,
    pub key: SqlCipherKey,
    pub identity_id: String,
    pub device_id: String,
    pub mailbox: String,
    pub client: Option<WeiYiClient>,
}

impl UserFixture {
    pub fn client(&self) -> &WeiYiClient {
        self.client.as_ref().expect("用户客户端当前已关闭")
    }

    pub fn client_mut(&mut self) -> &mut WeiYiClient {
        self.client.as_mut().expect("用户客户端当前已关闭")
    }

    /// 返回本用户本地数据库为该群分配的独立 `conversation_id`。
    pub fn group_conv_id(&self, group_id: &str) -> String {
        self.client()
            .get_group_detail(group_id)
            .expect("读取用户本地群会话 ID 失败")
            .conversation_id
    }

    /// 优雅关闭 SQLCipher 连接以释放 Windows 文件锁（供子进程崩溃测试或模拟重启调用）。
    pub fn close_client(&mut self) {
        if let Some(c) = self.client.take() {
            c.close().expect("关闭客户端 SQLCipher 连接失败");
        }
    }

    /// 重新打开同一 SQLCipher 文件，验证重启后状态完全从密文库恢复。
    pub fn reopen_client(&mut self, clock: Arc<dyn CoreClock>, transport: Arc<dyn RelayTransport>) {
        self.close_client();
        let provider =
            StaticMasterKeyProvider::new(self.key.clone(), KeystoreSecurityLevel::StrongBox);
        let client = WeiYiClient::open_with_deps(&self.db_path, &provider, clock, transport, false)
            .expect("重启重新打开 SQLCipher 客户端失败");
        self.client = Some(client);
    }
}

/// 独立双 HTTPS 驿站（N1 / N2）真实运行环境。
pub struct DualRelayEnv {
    pub temp_dir: TempDir,
    pub clock: Arc<MockClock>,
    pub tls: TlsFixture,
    pub ca_pem_path: PathBuf,
    pub rt: tokio::runtime::Runtime,
    pub n1: Option<RelayHandle>,
    pub n2: Option<RelayHandle>,
    pub n1_addr: SocketAddr,
    pub n2_addr: SocketAddr,
    pub n1_url: String,
    pub n2_url: String,
    pub n1_dir: PathBuf,
    pub n2_dir: PathBuf,
    pub n1_key: RelaySigningKey,
    pub n2_key: RelaySigningKey,
}

impl DualRelayEnv {
    /// 启动默认双 HTTPS 驿站（N1 与 N2 各自独立数据目录、独立签名密钥、独立 TLS 监听端口）。
    pub fn start_default() -> Self {
        let mut limits = RelayLimits::default();
        limits.rate_limit_post_per_window = 50_000;
        limits.rate_limit_get_per_window = 50_000;
        limits.rate_limit_receipt_per_window = 50_000;
        limits.reclaim_interval_ms = 200;
        Self::start_with_limits(limits.clone(), limits)
    }

    /// 使用自定义配额/高水位限制启动双 HTTPS 驿站（供 T05 满盘高水位等场景使用）。
    pub fn start_with_limits(limits_n1: RelayLimits, limits_n2: RelayLimits) -> Self {
        weiyi_relay::ensure_crypto_provider();
        let temp_dir = TempDir::new().expect("创建 E2E 临时目录失败");
        let n1_dir = temp_dir.path().join("relay_n1");
        let n2_dir = temp_dir.path().join("relay_n2");
        let clients_dir = temp_dir.path().join("clients");
        std::fs::create_dir_all(&n1_dir).unwrap();
        std::fs::create_dir_all(&n2_dir).unwrap();
        std::fs::create_dir_all(&clients_dir).unwrap();

        let tls = TlsFixture::generate();
        let ca_pem_path = temp_dir.path().join("test_ca.pem");
        std::fs::write(&ca_pem_path, &tls.cert_pem).unwrap();

        let clock = Arc::new(MockClock::new(BASE_TIME_MS));
        let n1_key = RelaySigningKey::new(1, [0x31u8; 32]);
        let n2_key = RelaySigningKey::new(1, [0x62u8; 32]);

        let mut cfg1 =
            RelayConfig::for_test_with_key("relay-n1-selfhost", n1_dir.clone(), n1_key.clone());
        cfg1.tls = Some(TlsConfig::PemBytes {
            cert_pem: tls.cert_pem.clone(),
            key_pem: tls.key_pem.clone(),
        });
        cfg1.limits = limits_n1;

        let mut cfg2 =
            RelayConfig::for_test_with_key("relay-n2-selfhost", n2_dir.clone(), n2_key.clone());
        cfg2.tls = Some(TlsConfig::PemBytes {
            cert_pem: tls.cert_pem.clone(),
            key_pem: tls.key_pem.clone(),
        });
        cfg2.limits = limits_n2;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("创建双驿站 Tokio 运行时失败");

        let (h1, h2) = rt.block_on(async {
            let h1 = RelayServer::start(cfg1, clock.clone())
                .await
                .expect("启动 N1 HTTPS 驿站失败");
            let h2 = RelayServer::start(cfg2, clock.clone())
                .await
                .expect("启动 N2 HTTPS 驿站失败");
            (h1, h2)
        });

        let n1_addr = h1.local_addr();
        let n2_addr = h2.local_addr();
        let n1_url = h1.base_url().to_string();
        let n2_url = h2.base_url().to_string();
        assert!(n1_url.starts_with("https://"));
        assert!(n2_url.starts_with("https://"));

        Self {
            temp_dir,
            clock,
            tls,
            ca_pem_path,
            rt,
            n1: Some(h1),
            n2: Some(h2),
            n1_addr,
            n2_addr,
            n1_url,
            n2_url,
            n1_dir,
            n2_dir,
            n1_key,
            n2_key,
        }
    }

    pub fn core_clock(&self) -> Arc<dyn CoreClock> {
        Arc::new(RelayClockAdapter(Arc::clone(&self.clock)))
    }

    /// 构造严格 HTTPS 传输客户端（`allow_insecure_localhost = false`，信任测试自签 CA）。
    pub fn build_http_transport(&self) -> Arc<HttpRelayTransport> {
        Arc::new(
            HttpRelayTransport::new(false, Some(&self.tls.cert_pem))
                .expect("构造 HTTPS HttpRelayTransport 失败"),
        )
    }

    /// 构造同步 `reqwest::blocking::Client`，用于直接验证驿站 403/410/507 与墓碑边界。
    pub fn build_raw_http_client(&self) -> reqwest::blocking::Client {
        let cert = reqwest::Certificate::from_pem(&self.tls.cert_pem).unwrap();
        reqwest::blocking::Client::builder()
            .add_root_certificate(cert)
            .timeout(Duration::from_secs(10))
            .no_proxy()
            .build()
            .expect("构造原始 HTTPS 客户端失败")
    }

    pub fn stop_n1(&mut self) {
        if let Some(h) = self.n1.take() {
            self.rt.block_on(h.shutdown());
        }
    }

    pub fn stop_n2(&mut self) {
        if let Some(h) = self.n2.take() {
            self.rt.block_on(h.shutdown());
        }
    }

    /// 在相同监听地址、相同数据目录与相同密钥下重启 N1。
    pub fn restart_n1(&mut self, limits: RelayLimits) {
        self.stop_n1();
        let mut cfg = RelayConfig::for_test_with_key(
            "relay-n1-selfhost",
            self.n1_dir.clone(),
            self.n1_key.clone(),
        );
        cfg.bind_addr = self.n1_addr;
        cfg.tls = Some(TlsConfig::PemBytes {
            cert_pem: self.tls.cert_pem.clone(),
            key_pem: self.tls.key_pem.clone(),
        });
        cfg.limits = limits;
        let clock = Arc::clone(&self.clock);
        let h = self
            .rt
            .block_on(async move { RelayServer::start(cfg, clock).await })
            .expect("重启 N1 HTTPS 驿站失败");
        self.n1 = Some(h);
    }

    /// 在相同监听地址、相同数据目录与相同密钥下重启 N2。
    pub fn restart_n2(&mut self, limits: RelayLimits) {
        self.stop_n2();
        let mut cfg = RelayConfig::for_test_with_key(
            "relay-n2-selfhost",
            self.n2_dir.clone(),
            self.n2_key.clone(),
        );
        cfg.bind_addr = self.n2_addr;
        cfg.tls = Some(TlsConfig::PemBytes {
            cert_pem: self.tls.cert_pem.clone(),
            key_pem: self.tls.key_pem.clone(),
        });
        cfg.limits = limits;
        let clock = Arc::clone(&self.clock);
        let h = self
            .rt
            .block_on(async move { RelayServer::start(cfg, clock).await })
            .expect("重启 N2 HTTPS 驿站失败");
        self.n2 = Some(h);
    }

    pub fn n1_db_path(&self) -> PathBuf {
        self.n1_dir.join("relay.db")
    }

    pub fn n2_db_path(&self) -> PathBuf {
        self.n2_dir.join("relay.db")
    }

    pub fn mint_token_for(
        &self,
        is_n1: bool,
        mailbox: &str,
        device_id: Option<&str>,
        scope: CapabilityScope,
        ttl_ms: u64,
    ) -> String {
        let now_ms = self.clock.now_ms();
        let (relay_id, key) = if is_n1 {
            ("relay-n1-selfhost", &self.n1_key)
        } else {
            ("relay-n2-selfhost", &self.n2_key)
        };
        let claims = CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: format!("tok_{}_{}", relay_id, uuid::Uuid::new_v4().simple()),
            key_version: key.key_version,
            relay_id: relay_id.to_string(),
            mailbox_handle: mailbox.to_string(),
            device_id: device_id.map(|s| s.to_string()),
            scope,
            issued_at_ms: now_ms.saturating_sub(1_000),
            expires_at_ms: now_ms.saturating_add(ttl_ms),
            max_payload_bytes: Some(DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES),
        };
        sign_capability_token(&claims, key).expect("签发驿站能力令牌失败")
    }

    /// 创建拥有独立 SQLCipher 文件、独立随机密钥、独立身份与双 HTTPS 自托管驿站配置的新用户。
    pub fn create_user(
        &self,
        name: &str,
        transport: Arc<dyn RelayTransport>,
        group_binding_hash: &str,
    ) -> UserFixture {
        let safe_tag = format!(
            "{}_{}",
            name,
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
        let db_path = self
            .temp_dir
            .path()
            .join("clients")
            .join(format!("{safe_tag}.db"));
        let key = SqlCipherKey::generate();
        let provider = StaticMasterKeyProvider::new(key.clone(), KeystoreSecurityLevel::StrongBox);
        let mut client =
            WeiYiClient::open_with_deps(&db_path, &provider, self.core_clock(), transport, false)
                .expect("打开独立 SQLCipher 用户客户端失败");
        let id = client.create_identity(name).expect("创建本机身份失败");
        let mailbox = format!("mbx_{safe_tag}");
        let ttl = 90 * MAX_ENVELOPE_TTL_MS;

        let binding_hash = if group_binding_hash.len() >= 8 {
            group_binding_hash.to_string()
        } else {
            format!("gbh_{group_binding_hash}_bind")
        };

        for (idx, (is_n1, relay_id, base_url)) in [
            (true, "relay-n1-selfhost", self.n1_url.as_str()),
            (false, "relay-n2-selfhost", self.n2_url.as_str()),
        ]
        .into_iter()
        .enumerate()
        {
            let cfg = LocalRelayConfig {
                relay_id: relay_id.to_string(),
                base_url: base_url.to_string(),
                mailbox_handle: mailbox.clone(),
                read_token: self.mint_token_for(
                    is_n1,
                    &mailbox,
                    Some(&id.device_id),
                    CapabilityScope::Read,
                    ttl,
                ),
                ack_token: self.mint_token_for(
                    is_n1,
                    &mailbox,
                    Some(&id.device_id),
                    CapabilityScope::Ack,
                    ttl,
                ),
                contact_write_token: self.mint_token_for(
                    is_n1,
                    &mailbox,
                    None,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::Contact,
                    },
                    ttl,
                ),
                group_write_token: Some(self.mint_token_for(
                    is_n1,
                    &mailbox,
                    None,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::Group {
                            group_binding_hash: binding_hash.clone(),
                        },
                    },
                    ttl,
                )),
                group_receipt_write_token: Some(self.mint_token_for(
                    is_n1,
                    &mailbox,
                    None,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::GroupReceipt {
                            group_binding_hash: binding_hash.clone(),
                        },
                    },
                    ttl,
                )),
                priority: idx as u8,
                is_default_recommended: false,
                enabled: true,
            };
            client.upsert_relay(cfg).expect("配置自托管驿站失败");
        }

        UserFixture {
            name: name.to_string(),
            db_path,
            key,
            identity_id: id.identity_id,
            device_id: id.device_id,
            mailbox,
            client: Some(client),
        }
    }

    /// 为单次加友邀请签发 N1 + N2 双临时邀请信箱能力令牌。
    pub fn provision_temp_invite_relays(
        &self,
        device_id: &str,
        temp_mailbox: &str,
    ) -> Vec<TempInviteRelayConfig> {
        let ttl = MAX_ENVELOPE_TTL_MS;
        [
            (true, "relay-n1-selfhost", self.n1_url.as_str()),
            (false, "relay-n2-selfhost", self.n2_url.as_str()),
        ]
        .into_iter()
        .map(|(is_n1, relay_id, base_url)| TempInviteRelayConfig {
            relay_id: relay_id.to_string(),
            base_url: base_url.to_string(),
            mailbox_handle: temp_mailbox.to_string(),
            read_token: self.mint_token_for(
                is_n1,
                temp_mailbox,
                Some(device_id),
                CapabilityScope::Read,
                ttl,
            ),
            write_token: self.mint_token_for(
                is_n1,
                temp_mailbox,
                None,
                CapabilityScope::Write {
                    grant: WriteGrantKind::TempInvite { max_envelopes: 2 },
                },
                ttl,
            ),
            ack_token: self.mint_token_for(
                is_n1,
                temp_mailbox,
                Some(device_id),
                CapabilityScope::Ack,
                ttl,
            ),
        })
        .collect()
    }

    /// 通过真实双 HTTPS 驿站完成 A 与 B 扫码/口令核验建友，返回双方一致的单聊会话 ID。
    pub fn make_verified_friends(&self, a: &mut UserFixture, b: &mut UserFixture) -> String {
        let temp_mbx = format!(
            "tmp_inv_{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        );
        let temp_relays = self.provision_temp_invite_relays(&a.device_id, &temp_mbx);
        let invite = a
            .client_mut()
            .create_contact_invite(Some(3600), Some(temp_relays))
            .expect("生成单次加友邀请失败");

        let preview = b
            .client()
            .preview_contact_invite(&invite.invite_code)
            .expect("离线预览邀请口令失败");
        assert!(!preview.is_expired);
        assert_eq!(preview.inviter_identity_id, a.identity_id);

        b.client_mut()
            .send_contact_request(&invite.invite_code)
            .expect("发送加友请求失败");
        b.client_mut().sync_now().expect("B 同步发请求失败");

        a.client_mut().sync_now().expect("A 同步收请求失败");
        let pending = a.client().list_pending_invites().unwrap();
        let req_inv = pending
            .iter()
            .find(|p| {
                p.kind == "contact_incoming"
                    && p.peer_identity_id.as_deref() == Some(&b.identity_id)
            })
            .expect("A 未收到 B 的加友待确认请求");
        let contact_b = a
            .client_mut()
            .accept_contact_request(&req_inv.invite_id)
            .expect("A 同意加友失败");
        a.client_mut()
            .sync_now()
            .expect("A 同步发回执与 Welcome 失败");

        b.client_mut()
            .sync_now()
            .expect("B 同步加入单聊 MLS 组失败");
        a.client_mut().sync_now().expect("A 同步确认失败");

        let conv_id = contact_b
            .direct_conversation_id
            .expect("A 侧缺少单聊会话 ID");
        let contact_a = b
            .client()
            .get_contact(&a.identity_id)
            .unwrap()
            .expect("B 侧未建立已验证联系人 A");
        assert_eq!(
            contact_a.direct_conversation_id.as_deref(),
            Some(conv_id.as_str())
        );
        conv_id
    }

    /// 优雅停止双驿站并释放所有 Windows SQLite 文件锁。
    pub fn shutdown(mut self) {
        self.stop_n1();
        self.stop_n2();
    }
}

/// 包装真实 `HttpRelayTransport` 的受控传输代理：
/// - 支持在真实双 HTTPS 驿站上注入前 N 次网络抖动故障（T05）；
/// - 支持按信箱暂扣 `MlsCommit` 令新 Epoch 应用消息先到达（T11 乱序收敛）；
/// - 记录各信箱收到的入站封数（验证群回执定向路由绝不广播给无关成员）。
pub struct ControlledRelayTransport {
    inner: Arc<HttpRelayTransport>,
    jitter_failures_remaining: AtomicUsize,
    hold_commits_mailboxes: Mutex<HashSet<String>>,
    /// `(relay_base_url, mailbox_handle) -> Vec<InboxItem>`
    held_commits: Mutex<HashMap<(String, String), Vec<InboxItem>>>,
    /// `mailbox_handle -> 累计 POST /v1/envelopes 次数`
    post_count_by_mailbox: Mutex<HashMap<String, usize>>,
}

impl ControlledRelayTransport {
    pub fn new(inner: Arc<HttpRelayTransport>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            jitter_failures_remaining: AtomicUsize::new(0),
            hold_commits_mailboxes: Mutex::new(HashSet::new()),
            held_commits: Mutex::new(HashMap::new()),
            post_count_by_mailbox: Mutex::new(HashMap::new()),
        })
    }

    pub fn inject_jitter_failures(&self, count: usize) {
        self.jitter_failures_remaining
            .store(count, Ordering::SeqCst);
    }

    pub fn set_hold_commits_for_mailbox(&self, mailbox: &str, hold: bool) {
        let mut set = self.hold_commits_mailboxes.lock().unwrap();
        if hold {
            set.insert(mailbox.to_string());
        } else {
            set.remove(mailbox);
        }
    }

    pub fn held_commit_count(&self, mailbox: &str) -> usize {
        let map = self.held_commits.lock().unwrap();
        map.iter()
            .filter(|((_, m), _)| m == mailbox)
            .map(|(_, v)| v.len())
            .sum()
    }

    pub fn post_count_for_mailbox(&self, mailbox: &str) -> usize {
        *self
            .post_count_by_mailbox
            .lock()
            .unwrap()
            .get(mailbox)
            .unwrap_or(&0)
    }

    pub fn reset_post_counts(&self) {
        self.post_count_by_mailbox.lock().unwrap().clear();
    }

    fn consume_jitter(&self) -> Result<(), TransportError> {
        let prev =
            self.jitter_failures_remaining
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
                    if v > 0 { Some(v - 1) } else { None }
                });
        if prev.is_ok() {
            Err(TransportError::Network(
                "simulated network jitter timeout".into(),
            ))
        } else {
            Ok(())
        }
    }

    fn is_mls_commit_item(item: &InboxItem) -> bool {
        let Ok(raw) = STANDARD.decode(&item.ciphertext_b64) else {
            return false;
        };
        matches!(
            serde_json::from_slice::<CiphertextContainer>(&raw),
            Ok(CiphertextContainer::MlsCommit { .. })
        )
    }
}

impl RelayTransport for ControlledRelayTransport {
    fn post_envelope(
        &self,
        base_url: &str,
        write_token: &str,
        req: &PostEnvelopeRequest,
    ) -> Result<PostEnvelopeResponse, TransportError> {
        self.consume_jitter()?;
        let resp = self.inner.post_envelope(base_url, write_token, req)?;
        *self
            .post_count_by_mailbox
            .lock()
            .unwrap()
            .entry(req.mailbox_handle.clone())
            .or_insert(0) += 1;
        Ok(resp)
    }

    fn get_inbox(
        &self,
        base_url: &str,
        read_token: &str,
        query: GetInboxQuery,
    ) -> Result<GetInboxResponse, TransportError> {
        self.consume_jitter()?;
        let mut resp = self.inner.get_inbox(base_url, read_token, query)?;

        let hold_set = self.hold_commits_mailboxes.lock().unwrap().clone();
        let mut held_map = self.held_commits.lock().unwrap();

        // 判断哪些信箱在本轮被暂扣 Commit
        let mut kept = Vec::with_capacity(resp.items.len());
        let mut seen_mailbox: Option<String> = None;
        for item in resp.items {
            seen_mailbox = Some(item.mailbox_handle.clone());
            if hold_set.contains(&item.mailbox_handle) && Self::is_mls_commit_item(&item) {
                held_map
                    .entry((base_url.to_string(), item.mailbox_handle.clone()))
                    .or_default()
                    .push(item);
            } else {
                kept.push(item);
            }
        }

        // 若某信箱已解除暂扣，则在拉取结果前部放回真实驿站曾下发的 Commit（保留原 ack_token）
        let released_keys: Vec<(String, String)> = held_map
            .keys()
            .filter(|(u, m)| u == base_url && !hold_set.contains(m))
            .cloned()
            .collect();
        let mut released = Vec::new();
        for key in released_keys {
            // 若本次响应有明确信箱且不匹配则跳过，避免跨信箱串放
            if let Some(mbx) = &seen_mailbox {
                if &key.1 != mbx {
                    continue;
                }
            }
            if let Some(items) = held_map.remove(&key) {
                released.extend(items);
            }
        }

        released.extend(kept);
        resp.items = released;
        Ok(resp)
    }

    fn post_receipt(
        &self,
        base_url: &str,
        ack_token_bearer: &str,
        req: &PostReceiptRequest,
    ) -> Result<PostReceiptResponse, TransportError> {
        self.consume_jitter()?;
        self.inner.post_receipt(base_url, ack_token_bearer, req)
    }

    fn get_health(&self, base_url: &str) -> Result<HealthResponse, TransportError> {
        self.inner.get_health(base_url)
    }
}

/// 扫描文件（包括数据库主文件、WAL、SHM）的原始字节中是否存在明文标记。
pub fn scan_file_bytes_for_canary(path: &Path, canary: &[u8]) -> usize {
    let Ok(bytes) = std::fs::read(path) else {
        return 0;
    };
    if canary.is_empty() || bytes.len() < canary.len() {
        return 0;
    }
    bytes.windows(canary.len()).filter(|w| *w == canary).count()
}

/// 扫描 SQLite/SQLCipher 数据库及其 `-wal`/`-shm` 伴生文件，返回全部明文标记命中总数。
pub fn scan_db_bundle_for_canary(db_path: &Path, canary: &str) -> usize {
    let needle = canary.as_bytes();
    let base = db_path.to_string_lossy();
    let candidates = [
        db_path.to_path_buf(),
        PathBuf::from(format!("{base}-wal")),
        PathBuf::from(format!("{base}-shm")),
    ];
    candidates
        .iter()
        .map(|p| scan_file_bytes_for_canary(p, needle))
        .sum()
}

/// 计算排序浮点切片的分位数（线性最近秩法，单位毫秒）。
pub fn percentile_ms(samples: &[f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = (((sorted.len() as f64) * p).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}

/// 采集当前进程常驻内存（Working Set / RSS，单位 KiB），兼容 Windows 与 Linux。
pub fn current_process_rss_kib() -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct ProcessMemoryCounters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut core::ffi::c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut core::ffi::c_void,
                ppsmem_counters: *mut ProcessMemoryCounters,
                cb: u32,
            ) -> i32;
        }
        let mut counters = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool_usage: 0,
            quota_paged_pool_usage: 0,
            quota_peak_non_paged_pool_usage: 0,
            quota_non_paged_pool_usage: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters as *mut ProcessMemoryCounters,
                counters.cb,
            )
        };
        if ok != 0 {
            Some((counters.working_set_size as u64) / 1024)
        } else {
            None
        }
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let num = rest.split_whitespace().next()?;
                return num.parse::<u64>().ok();
            }
        }
        None
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        None
    }
}
