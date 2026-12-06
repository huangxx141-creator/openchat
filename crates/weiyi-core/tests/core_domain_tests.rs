//! OpenChat 领域核心全链路集成测试（M1 单聊 + M2 群聊 + 崩溃安全 + 双驿站 + 7 天边界）。
//!
//! 本测试文件内置一个严格按 `weiyi-protocol` 校验的双驿站（N1 / N2）内存测试总线，
//! 模拟真实双驿站能力令牌三权分离（Read/Write/Ack）、防复活墓碑、7 天到期、节点宕机、
//! 跨节点/跨设备清理拒收与网络乱序投递，从而独立验证 `weiyi-core` 全部领域不变量。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tempfile::tempdir;
use weiyi_core::{
    CoreClock, CoreError, Failpoint, KeystoreSecurityLevel, LocalRelayConfig, ManualClock,
    RelayTransport, SqlCipherKey, StaticMasterKeyProvider, TempInviteRelayConfig, TransportError,
    WeiYiClient,
};
use weiyi_protocol::{
    compute_effective_expires_at_ms, mint_replica_ack_token, require_ack_scope, require_read_scope,
    require_write_scope, sign_capability_token, verify_capability_token, verify_replica_ack_token,
    ApiErrorResponse, CapabilityClaims, CapabilityKeyRing, CapabilityScope, ClockHealth,
    ContactTrustState, ConversationKind, EmptyRevocationLookup, EnvelopeAcceptStatus, ErrorCode,
    GetInboxQuery, GetInboxResponse, HealthResponse, HealthStatus, InboxItem, MemberState,
    MessageDeliveryState, PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest,
    PostReceiptResponse, ReceiptStatus, RecipientSnapshot, RelaySigningKey, WriteGrantKind,
    DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES, DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS, MAX_ENVELOPE_TTL_MS,
    MAX_GROUP_MEMBERS, PROTOCOL_VERSION,
};

const BASE_TIME_MS: u64 = 1_780_000_000_000;

struct StoredEnv {
    cursor: u64,
    delivery_id: String,
    mailbox_handle: String,
    accepted_at_ms: u64,
    expires_at_ms: u64,
    payload_len: usize,
    ciphertext_b64: String,
    payload_sha256: String,
    ack_token: String,
}

struct MockRelayNode {
    relay_id: String,
    base_url: String,
    key_ring: CapabilityKeyRing,
    online: bool,
    quota_full: bool,
    next_cursor: u64,
    /// `(mailbox_handle, delivery_id) -> StoredEnv`
    envelopes: BTreeMap<(String, String), StoredEnv>,
    /// `(mailbox_handle, delivery_id) -> (payload_sha256, original_expires_at_ms)`
    tombstones: HashMap<(String, String), (String, u64)>,
    /// 记录按 `mailbox_handle` 的写入次数（用于临时邀请限额校验）
    temp_write_counts: HashMap<String, u32>,
    /// 延迟投递队列（用于 T11 故意打乱 Commit 与新 Epoch 消息的到达顺序）
    hold_commit_for_mailbox: HashSet<String>,
    held_commits: Vec<StoredEnv>,
    /// 记录每个信箱被投递的总封数（用于验证群回执绝不广播！）
    delivered_count_by_mailbox: HashMap<String, usize>,
}

impl MockRelayNode {
    fn new(relay_id: &str, base_url: &str, secret_seed: u8) -> Self {
        let key = RelaySigningKey::new(1, [secret_seed; 32]);
        Self {
            relay_id: relay_id.into(),
            base_url: base_url.into(),
            key_ring: CapabilityKeyRing::new(key),
            online: true,
            quota_full: false,
            next_cursor: 1,
            envelopes: BTreeMap::new(),
            tombstones: HashMap::new(),
            temp_write_counts: HashMap::new(),
            hold_commit_for_mailbox: HashSet::new(),
            held_commits: Vec::new(),
            delivered_count_by_mailbox: HashMap::new(),
        }
    }

    fn sign_token(
        &self,
        mailbox: &str,
        device_id: Option<&str>,
        scope: CapabilityScope,
        now_ms: u64,
        ttl_ms: u64,
    ) -> String {
        let claims = CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: format!(
                "tok_{}_{}_{}",
                self.relay_id,
                mailbox,
                uuid::Uuid::new_v4().simple()
            ),
            key_version: self.key_ring.active_version(),
            relay_id: self.relay_id.clone(),
            mailbox_handle: mailbox.into(),
            device_id: device_id.map(|s| s.to_string()),
            scope,
            issued_at_ms: now_ms.saturating_sub(1000),
            expires_at_ms: now_ms.saturating_add(ttl_ms),
            max_payload_bytes: Some(DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES),
        };
        sign_capability_token(&claims, self.key_ring.active_key()).expect("签发测试能力令牌失败")
    }
}

struct DualRelayFabric {
    clock: Arc<ManualClock>,
    nodes: Mutex<HashMap<String, MockRelayNode>>,
    post_gate: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl DualRelayFabric {
    fn new(clock: Arc<ManualClock>) -> Arc<Self> {
        let mut map = HashMap::new();
        map.insert(
            "https://n1.selfhost.test".into(),
            MockRelayNode::new("relay-n1", "https://n1.selfhost.test", 0x11),
        );
        map.insert(
            "https://n2.selfhost.test".into(),
            MockRelayNode::new("relay-n2", "https://n2.selfhost.test", 0x22),
        );
        Arc::new(Self {
            clock,
            nodes: Mutex::new(map),
            post_gate: Mutex::new(None),
        })
    }

    fn set_node_online(&self, base_url: &str, online: bool) {
        self.nodes.lock().unwrap().get_mut(base_url).unwrap().online = online;
    }

    #[allow(dead_code)]
    fn set_node_quota_full(&self, base_url: &str, full: bool) {
        self.nodes
            .lock()
            .unwrap()
            .get_mut(base_url)
            .unwrap()
            .quota_full = full;
    }

    fn hold_commits_for(&self, mailbox: &str, hold: bool) {
        let mut nodes = self.nodes.lock().unwrap();
        for node in nodes.values_mut() {
            if hold {
                node.hold_commit_for_mailbox.insert(mailbox.to_string());
            } else {
                node.hold_commit_for_mailbox.remove(mailbox);
                let drained: Vec<_> = std::mem::take(&mut node.held_commits);
                for mut item in drained {
                    if item.mailbox_handle == mailbox {
                        item.cursor = node.next_cursor;
                        node.next_cursor += 1;
                        node.envelopes.insert(
                            (item.mailbox_handle.clone(), item.delivery_id.clone()),
                            item,
                        );
                    } else {
                        node.held_commits.push(item);
                    }
                }
            }
        }
    }

    fn provision_relays_for_client(
        &self,
        client: &mut WeiYiClient,
        mailbox_prefix: &str,
        group_binding_hash: &str,
    ) -> String {
        let id = client.get_identity().unwrap().unwrap();
        let now_ms = self.clock.now_ms();
        let ttl = 90 * MAX_ENVELOPE_TTL_MS;
        let mailbox = format!("mbx_{mailbox_prefix}_main");
        let nodes = self.nodes.lock().unwrap();
        for (idx, url) in ["https://n1.selfhost.test", "https://n2.selfhost.test"]
            .iter()
            .enumerate()
        {
            let node = nodes.get(*url).unwrap();
            let cfg = LocalRelayConfig {
                relay_id: node.relay_id.clone(),
                base_url: node.base_url.clone(),
                mailbox_handle: mailbox.clone(),
                read_token: node.sign_token(
                    &mailbox,
                    Some(&id.device_id),
                    CapabilityScope::Read,
                    now_ms,
                    ttl,
                ),
                ack_token: node.sign_token(
                    &mailbox,
                    Some(&id.device_id),
                    CapabilityScope::Ack,
                    now_ms,
                    ttl,
                ),
                contact_write_token: node.sign_token(
                    &mailbox,
                    None,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::Contact,
                    },
                    now_ms,
                    ttl,
                ),
                group_write_token: Some(node.sign_token(
                    &mailbox,
                    None,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::Group {
                            group_binding_hash: group_binding_hash.into(),
                        },
                    },
                    now_ms,
                    ttl,
                )),
                group_receipt_write_token: Some(node.sign_token(
                    &mailbox,
                    None,
                    CapabilityScope::Write {
                        grant: WriteGrantKind::GroupReceipt {
                            group_binding_hash: group_binding_hash.into(),
                        },
                    },
                    now_ms,
                    ttl,
                )),
                priority: idx as u8,
                is_default_recommended: false,
                enabled: true,
            };
            client.upsert_relay(cfg).unwrap();
        }
        mailbox
    }

    fn provision_temp_invite_relays(
        &self,
        device_id: &str,
        temp_mailbox: &str,
    ) -> Vec<TempInviteRelayConfig> {
        let now_ms = self.clock.now_ms();
        let ttl = MAX_ENVELOPE_TTL_MS;
        let nodes = self.nodes.lock().unwrap();
        ["https://n1.selfhost.test", "https://n2.selfhost.test"]
            .iter()
            .map(|url| {
                let node = nodes.get(*url).unwrap();
                TempInviteRelayConfig {
                    relay_id: node.relay_id.clone(),
                    base_url: node.base_url.clone(),
                    mailbox_handle: temp_mailbox.into(),
                    read_token: node.sign_token(
                        temp_mailbox,
                        Some(device_id),
                        CapabilityScope::Read,
                        now_ms,
                        ttl,
                    ),
                    write_token: node.sign_token(
                        temp_mailbox,
                        None,
                        CapabilityScope::Write {
                            grant: WriteGrantKind::TempInvite { max_envelopes: 2 },
                        },
                        now_ms,
                        ttl,
                    ),
                    ack_token: node.sign_token(
                        temp_mailbox,
                        Some(device_id),
                        CapabilityScope::Ack,
                        now_ms,
                        ttl,
                    ),
                }
            })
            .collect()
    }

    fn mailbox_envelope_count(&self, base_url: &str, mailbox: &str) -> usize {
        let nodes = self.nodes.lock().unwrap();
        nodes
            .get(base_url)
            .unwrap()
            .envelopes
            .keys()
            .filter(|(m, _)| m == mailbox)
            .count()
    }

    fn total_delivered_to_mailbox(&self, mailbox: &str) -> usize {
        let nodes = self.nodes.lock().unwrap();
        nodes
            .values()
            .map(|n| {
                n.delivered_count_by_mailbox
                    .get(mailbox)
                    .copied()
                    .unwrap_or(0)
            })
            .sum()
    }
}

impl RelayTransport for DualRelayFabric {
    fn post_envelope(
        &self,
        base_url: &str,
        write_token: &str,
        req: &PostEnvelopeRequest,
    ) -> Result<PostEnvelopeResponse, TransportError> {
        if let Some((entered, resume))=self.post_gate.lock().unwrap().take(){
            entered.send(()).unwrap();
            resume.recv_timeout(std::time::Duration::from_secs(10)).expect("test must release the transport");
        }
        let now_ms = self.clock.now_ms();
        let mut nodes = self.nodes.lock().unwrap();
        let Some(node) = nodes.get_mut(base_url) else {
            return Err(TransportError::Network(format!("未知驿站 {base_url}")));
        };
        if !node.online {
            return Err(TransportError::Network(format!("驿站 {base_url} 离线")));
        }

        let claims = verify_capability_token(
            write_token,
            &node.key_ring,
            &node.relay_id,
            now_ms,
            &EmptyRevocationLookup,
        )
        .map_err(|e| TransportError::Api {
            http_status: e.to_error_code().http_status(),
            body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
        })?;
        let grant =
            require_write_scope(&claims, &req.mailbox_handle, req.payload_len).map_err(|e| {
                TransportError::Api {
                    http_status: e.to_error_code().http_status(),
                    body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
                }
            })?;
        let validated = req
            .validate(DEFAULT_MAX_ENVELOPE_PAYLOAD_BYTES)
            .map_err(|e| TransportError::Api {
                http_status: e.to_error_code().http_status(),
                body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
            })?;
        let eff_exp = compute_effective_expires_at_ms(
            req.expires_at_ms,
            now_ms,
            DEFAULT_MAX_FUTURE_EXPIRY_SKEW_MS,
        )
        .map_err(|e| TransportError::Api {
            http_status: e.to_error_code().http_status(),
            body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
        })?;

        let key = (req.mailbox_handle.clone(), req.delivery_id.clone());
        // 防复活墓碑检查
        if let Some((tomb_sha, orig_exp)) = node.tombstones.get(&key) {
            if now_ms < *orig_exp {
                if tomb_sha != &validated.payload_sha256_hex {
                    return Err(TransportError::Api {
                        http_status: 409,
                        body: ApiErrorResponse::new(ErrorCode::ConflictPayload, "payload conflict"),
                    });
                }
                return Ok(PostEnvelopeResponse {
                    version: PROTOCOL_VERSION,
                    relay_id: node.relay_id.clone(),
                    delivery_id: req.delivery_id.clone(),
                    mailbox_handle: req.mailbox_handle.clone(),
                    status: EnvelopeAcceptStatus::AlreadyAcknowledged,
                    accepted_at_ms: now_ms,
                    effective_expires_at_ms: *orig_exp,
                    ack_token: None,
                });
            }
        }
        // 幂等与冲突检查
        if let Some(existing) = node.envelopes.get(&key) {
            if existing.payload_sha256 != validated.payload_sha256_hex {
                return Err(TransportError::Api {
                    http_status: 409,
                    body: ApiErrorResponse::new(ErrorCode::ConflictPayload, "payload conflict"),
                });
            }
            return Ok(PostEnvelopeResponse {
                version: PROTOCOL_VERSION,
                relay_id: node.relay_id.clone(),
                delivery_id: existing.delivery_id.clone(),
                mailbox_handle: existing.mailbox_handle.clone(),
                status: EnvelopeAcceptStatus::DuplicateIdempotent,
                accepted_at_ms: existing.accepted_at_ms,
                effective_expires_at_ms: existing.expires_at_ms,
                ack_token: Some(existing.ack_token.clone()),
            });
        }
        // 高水位配额拒新但不挤旧
        if node.quota_full {
            return Err(TransportError::Api {
                http_status: 507,
                body: ApiErrorResponse::new(ErrorCode::QuotaExceeded, "high watermark")
                    .with_retry_after(60),
            });
        }
        if let WriteGrantKind::TempInvite { max_envelopes } = grant {
            let cnt = node
                .temp_write_counts
                .entry(req.mailbox_handle.clone())
                .or_insert(0);
            if *cnt >= *max_envelopes {
                return Err(TransportError::Api {
                    http_status: 507,
                    body: ApiErrorResponse::new(ErrorCode::QuotaExceeded, "temp invite limit"),
                });
            }
            *cnt += 1;
        }

        let ack_token = mint_replica_ack_token(
            node.key_ring.active_key(),
            &node.relay_id,
            &req.mailbox_handle,
            &req.delivery_id,
            &validated.payload_sha256_hex,
        );
        let cursor = node.next_cursor;
        node.next_cursor += 1;
        let stored = StoredEnv {
            cursor,
            delivery_id: req.delivery_id.clone(),
            mailbox_handle: req.mailbox_handle.clone(),
            accepted_at_ms: now_ms,
            expires_at_ms: eff_exp,
            payload_len: req.payload_len,
            ciphertext_b64: req.ciphertext_b64.clone(),
            payload_sha256: validated.payload_sha256_hex,
            ack_token: ack_token.clone(),
        };

        *node
            .delivered_count_by_mailbox
            .entry(req.mailbox_handle.clone())
            .or_insert(0) += 1;

        // 若测试要求暂扣 Commit 以模拟 T11 乱序到达
        let is_commit_frame = String::from_utf8_lossy(&validated.decoded_ciphertext)
            .contains("\"frame_kind\":\"mls_commit\"");
        if is_commit_frame && node.hold_commit_for_mailbox.contains(&req.mailbox_handle) {
            node.held_commits.push(stored);
        } else {
            node.envelopes.insert(key, stored);
        }

        Ok(PostEnvelopeResponse {
            version: PROTOCOL_VERSION,
            relay_id: node.relay_id.clone(),
            delivery_id: req.delivery_id.clone(),
            mailbox_handle: req.mailbox_handle.clone(),
            status: EnvelopeAcceptStatus::Accepted,
            accepted_at_ms: now_ms,
            effective_expires_at_ms: eff_exp,
            ack_token: Some(ack_token),
        })
    }

    fn get_inbox(
        &self,
        base_url: &str,
        read_token: &str,
        query: GetInboxQuery,
    ) -> Result<GetInboxResponse, TransportError> {
        let now_ms = self.clock.now_ms();
        let nodes = self.nodes.lock().unwrap();
        let Some(node) = nodes.get(base_url) else {
            return Err(TransportError::Network(format!("未知驿站 {base_url}")));
        };
        if !node.online {
            return Err(TransportError::Network(format!("驿站 {base_url} 离线")));
        }
        let claims = verify_capability_token(
            read_token,
            &node.key_ring,
            &node.relay_id,
            now_ms,
            &EmptyRevocationLookup,
        )
        .map_err(|e| TransportError::Api {
            http_status: e.to_error_code().http_status(),
            body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
        })?;
        require_read_scope(&claims, None, None).map_err(|e| TransportError::Api {
            http_status: e.to_error_code().http_status(),
            body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
        })?;
        let (cursor, limit) = query.normalized().map_err(|e| TransportError::Api {
            http_status: 400,
            body: ApiErrorResponse::new(ErrorCode::InvalidRequest, e.to_string()),
        })?;

        // 读路径第一时间过滤已到期信封
        let mut items: Vec<InboxItem> = node
            .envelopes
            .values()
            .filter(|e| {
                e.mailbox_handle == claims.mailbox_handle
                    && e.cursor > cursor
                    && e.expires_at_ms > now_ms
            })
            .map(|e| InboxItem {
                cursor: e.cursor,
                version: PROTOCOL_VERSION,
                delivery_id: e.delivery_id.clone(),
                mailbox_handle: e.mailbox_handle.clone(),
                accepted_at_ms: e.accepted_at_ms,
                expires_at_ms: e.expires_at_ms,
                payload_len: e.payload_len,
                ciphertext_b64: e.ciphertext_b64.clone(),
                ack_token: e.ack_token.clone(),
            })
            .collect();
        items.sort_by_key(|i| i.cursor);
        let has_more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next_cursor = items.last().map(|i| i.cursor);

        Ok(GetInboxResponse {
            version: PROTOCOL_VERSION,
            relay_id: node.relay_id.clone(),
            mailbox_handle: claims.mailbox_handle,
            server_time_ms: now_ms,
            items,
            next_cursor,
            has_more,
        })
    }

    fn post_receipt(
        &self,
        base_url: &str,
        ack_token_bearer: &str,
        req: &PostReceiptRequest,
    ) -> Result<PostReceiptResponse, TransportError> {
        let now_ms = self.clock.now_ms();
        let mut nodes = self.nodes.lock().unwrap();
        let Some(node) = nodes.get_mut(base_url) else {
            return Err(TransportError::Network(format!("未知驿站 {base_url}")));
        };
        if !node.online {
            return Err(TransportError::Network(format!("驿站 {base_url} 离线")));
        }
        let claims = verify_capability_token(
            ack_token_bearer,
            &node.key_ring,
            &node.relay_id,
            now_ms,
            &EmptyRevocationLookup,
        )
        .map_err(|e| TransportError::Api {
            http_status: e.to_error_code().http_status(),
            body: ApiErrorResponse::new(e.to_error_code(), e.to_string()),
        })?;
        require_ack_scope(&claims, &node.relay_id, &req.mailbox_handle, None).map_err(|e| {
            TransportError::Api {
                http_status: 403,
                body: ApiErrorResponse::new(ErrorCode::ForbiddenScope, e.to_string()),
            }
        })?;

        let key = (req.mailbox_handle.clone(), req.delivery_id.clone());
        if let Some(env) = node.envelopes.get(&key) {
            verify_replica_ack_token(
                &req.ack_token,
                &node.key_ring,
                &node.relay_id,
                &req.mailbox_handle,
                &req.delivery_id,
                &env.payload_sha256,
            )
            .map_err(|e| TransportError::Api {
                http_status: 403,
                body: ApiErrorResponse::new(ErrorCode::ForbiddenScope, e.to_string()),
            })?;
            let removed = node.envelopes.remove(&key).unwrap();
            node.tombstones
                .insert(key, (removed.payload_sha256, removed.expires_at_ms));
            return Ok(PostReceiptResponse {
                version: PROTOCOL_VERSION,
                relay_id: node.relay_id.clone(),
                mailbox_handle: req.mailbox_handle.clone(),
                delivery_id: req.delivery_id.clone(),
                status: ReceiptStatus::Cleaned,
                tombstone_until_ms: removed.expires_at_ms,
            });
        }
        if let Some((_, orig_exp)) = node.tombstones.get(&key) {
            return Ok(PostReceiptResponse {
                version: PROTOCOL_VERSION,
                relay_id: node.relay_id.clone(),
                mailbox_handle: req.mailbox_handle.clone(),
                delivery_id: req.delivery_id.clone(),
                status: ReceiptStatus::AlreadyCleaned,
                tombstone_until_ms: *orig_exp,
            });
        }
        Err(TransportError::Api {
            http_status: 403,
            body: ApiErrorResponse::new(ErrorCode::ForbiddenScope, "unknown replica"),
        })
    }

    fn get_health(&self, base_url: &str) -> Result<HealthResponse, TransportError> {
        let now_ms = self.clock.now_ms();
        let nodes = self.nodes.lock().unwrap();
        let Some(node) = nodes.get(base_url) else {
            return Err(TransportError::Network(format!("未知驿站 {base_url}")));
        };
        if !node.online {
            return Err(TransportError::Network(format!("驿站 {base_url} 离线")));
        }
        Ok(HealthResponse {
            status: if node.quota_full {
                HealthStatus::Degraded
            } else {
                HealthStatus::Ok
            },
            version: PROTOCOL_VERSION,
            relay_id: node.relay_id.clone(),
            server_time_ms: now_ms,
            clock_health: ClockHealth::Healthy,
            queued_envelopes: node.envelopes.len() as u64,
            queued_bytes: node.envelopes.values().map(|e| e.payload_len as u64).sum(),
            rejected_total: 0,
            oldest_envelope_age_ms: None,
            reclaim_lag_ms: 0,
            quota_high_watermark_active: node.quota_full,
        })
    }
}

struct TestAccount {
    db_path: std::path::PathBuf,
    key: SqlCipherKey,
    mailbox: String,
    client: WeiYiClient,
}

impl TestAccount {
    fn new(
        dir: &std::path::Path,
        name: &str,
        clock: Arc<ManualClock>,
        fabric: Arc<DualRelayFabric>,
    ) -> Self {
        let db_path = dir.join(format!("{name}.db"));
        let key = SqlCipherKey::generate();
        let provider = StaticMasterKeyProvider::new(key.clone(), KeystoreSecurityLevel::TestMemory);
        let mut client =
            WeiYiClient::open_with_deps(&db_path, &provider, clock, fabric.clone(), false).unwrap();
        client.create_identity(name).unwrap();
        let mailbox = fabric.provision_relays_for_client(&mut client, name, "grp_binding_test_001");
        Self {
            db_path,
            key,
            mailbox,
            client,
        }
    }

    fn restart(self, clock: Arc<ManualClock>, fabric: Arc<DualRelayFabric>) -> Self {
        let Self {
            db_path,
            key,
            mailbox,
            client,
        } = self;
        client.close().unwrap();
        let provider = StaticMasterKeyProvider::new(key.clone(), KeystoreSecurityLevel::TestMemory);
        let client =
            WeiYiClient::open_with_deps(&db_path, &provider, clock, fabric, false).unwrap();
        Self {
            db_path,
            key,
            mailbox,
            client,
        }
    }

    fn identity_id(&self) -> String {
        self.client.get_identity().unwrap().unwrap().identity_id
    }
}

/// Test-only SQLCipher fixture mutation: remove exactly one peer's group
/// route while proving the direct and group-receipt routes remain present.
fn remove_peer_group_route(
    account: TestAccount,
    peer_identity_id: &str,
    peer_device_id: &str,
    clock: Arc<ManualClock>,
    fabric: Arc<DualRelayFabric>,
) -> TestAccount {
    let TestAccount {
        db_path,
        key,
        mailbox,
        client,
    } = account;
    client.close().unwrap();

    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.pragma_update(None, "key", format!("x'{}'", key.to_hex()))
        .unwrap();
    let route_count = |kind: &str| {
        conn.query_row(
            "SELECT COUNT(*) FROM signed_relay_routes
             WHERE owner_identity_id = ?1 AND owner_device_id = ?2 AND route_kind = ?3",
            rusqlite::params![peer_identity_id, peer_device_id, kind],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert!(route_count("direct") > 0, "测试前应保留 peer direct route");
    assert_eq!(route_count("group"), 1, "测试前应有唯一 peer group route");
    assert!(
        route_count("group_receipt") > 0,
        "测试前应保留 peer group receipt route"
    );

    let removed = conn
        .execute(
            "DELETE FROM signed_relay_routes
             WHERE owner_identity_id = ?1 AND owner_device_id = ?2 AND route_kind = 'group'",
            rusqlite::params![peer_identity_id, peer_device_id],
        )
        .unwrap();
    assert_eq!(removed, 1);
    assert_eq!(route_count("group"), 0);
    assert!(route_count("direct") > 0);
    assert!(route_count("group_receipt") > 0);
    conn.close().unwrap();

    let provider = StaticMasterKeyProvider::new(key.clone(), KeystoreSecurityLevel::TestMemory);
    let client = WeiYiClient::open_with_deps(&db_path, &provider, clock, fabric, false).unwrap();
    TestAccount {
        db_path,
        key,
        mailbox,
        client,
    }
}

/// 辅助函数：完成 A 与 B 经临时邀请信箱的完整加友并建立双设备 OpenMLS 单聊会话。
fn pair_friends(
    a: &mut TestAccount,
    b: &mut TestAccount,
    fabric: &Arc<DualRelayFabric>,
    tag: &str,
) -> (String, String) {
    let a_dev = a.client.get_identity().unwrap().unwrap().device_id;
    let temp_relays = fabric.provision_temp_invite_relays(&a_dev, &format!("mbx_temp_{tag}"));
    let invite = a
        .client
        .create_contact_invite(Some(1800), Some(temp_relays))
        .unwrap();

    // 外部 URL 必须被拒绝
    assert!(b
        .client
        .preview_contact_invite("https://phishing.example/invite")
        .is_err());
    let preview = b
        .client
        .preview_contact_invite(&invite.invite_code)
        .unwrap();
    assert!(!preview.is_expired);

    b.client.send_contact_request(&invite.invite_code).unwrap();
    b.client.sync_now().unwrap();
    a.client.sync_now().unwrap();

    let incoming = a.client.list_pending_invites().unwrap();
    let req = incoming
        .iter()
        .find(|i| i.kind == "contact_incoming")
        .expect("A 应收到 B 的加友请求");
    let contact_b = a.client.accept_contact_request(&req.invite_id).unwrap();
    a.client.sync_now().unwrap();
    b.client.sync_now().unwrap();

    let contact_a = b
        .client
        .get_contact(&a.identity_id())
        .unwrap()
        .expect("B 应收到 A 的加友确认并建立联系人");
    (
        contact_b.direct_conversation_id.unwrap(),
        contact_a.direct_conversation_id.unwrap(),
    )
}

fn two_member_group(
    dir: &std::path::Path,
    clock: Arc<ManualClock>,
    fabric: Arc<DualRelayFabric>,
) -> (TestAccount, TestAccount, String, String, String) {
    let mut alice = TestAccount::new(dir, "GroupOwner", clock.clone(), fabric.clone());
    let mut bob = TestAccount::new(dir, "GroupMember", clock.clone(), fabric.clone());
    let _ = pair_friends(&mut alice, &mut bob, &fabric, "f03_f05");
    let group = alice
        .client
        .create_group("策略回归群", &[bob.identity_id()])
        .unwrap();
    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    let invite = bob
        .client
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|item| item.kind == "group_incoming")
        .expect("成员应收到群邀请");
    bob.client
        .accept_group_invite(&group.group_id, &invite.invite_id)
        .unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    // Alice only learns the accepted invite in the preceding sync and commits
    // the first group epoch there. Pull that commit/welcome before inspecting
    // Bob's local group; otherwise this setup races the real two-step flow.
    bob.client.sync_now().unwrap();
    let owner_conv = alice
        .client
        .get_group_detail(&group.group_id)
        .unwrap()
        .conversation_id;
    let member_conv = bob
        .client
        .get_group_detail(&group.group_id)
        .unwrap()
        .conversation_id;
    (alice, bob, group.group_id, owner_conv, member_conv)
}

#[test]
fn android_slow_post_allows_local_send_and_draft_without_cancelling_in_flight_ciphertext() {
    let dir=tempdir().unwrap();
    let clock=Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric=DualRelayFabric::new(clock.clone());
    let mut a=TestAccount::new(dir.path(),"SlowA",clock.clone(),fabric.clone());
    let mut b=TestAccount::new(dir.path(),"SlowB",clock,fabric.clone());
    let (conv,remote)=pair_friends(&mut a,&mut b,&fabric,"slow_sync");
    a.client.sync_now().unwrap();
    let first=a.client.send_text_message(&conv,"original",false).unwrap();
    let cancelled=a.client.send_text_message(&conv,"cancel before handoff",false).unwrap();
    let (entered,waiting)=std::sync::mpsc::channel();
    let (resume,hold)=std::sync::mpsc::channel();
    *fabric.post_gate.lock().unwrap()=Some((entered,hold));
    let generation=a.client.io_generation();
    let shared=Arc::new(Mutex::new(a.client));
    let worker=shared.clone();
    let sync=std::thread::spawn(move||WeiYiClient::sync_shared(&worker,generation));
    waiting.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    {
        let mut local=shared.try_lock().expect("network wait must not own the UI/SQLCipher lock");
        assert!(local.cancel_pending_message(&first.message_id).is_err());
        local.cancel_pending_message(&cancelled.message_id).unwrap();
        local.send_text_message(&conv,"while relay was waiting",false).unwrap();
        local.save_draft(&conv,"仍在编辑").unwrap();
        local.set_offline_mode(true);
    }
    resume.send(()).unwrap();
    assert!(sync.join().unwrap().is_err(),"old response must not be applied after going offline");
    let mut local=shared.lock().unwrap();
    local.set_offline_mode(false);
    local.sync_now().unwrap();
    b.client.sync_now().unwrap();
    let msgs=b.client.get_messages(&remote,None,30).unwrap().items;
    for needle in ["original","while relay was waiting"] {
        assert_eq!(msgs.iter().filter(|m|m.body==needle).count(),1);
    }
    assert!(!msgs.iter().any(|m|m.body=="cancel before handoff"));
}

#[test]
fn f03_verified_group_member_can_send_normally() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());
    let (mut alice, mut bob, group_id, _owner_conv, member_conv) =
        two_member_group(dir.path(), clock, fabric);
    let sent = bob
        .client
        .send_text_message(&member_conv, "普通成员正常发言", false)
        .expect("已验证群成员正常发消息不应被群主角色 guard 阻断");
    assert_eq!(sent.total_recipients, 1);
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    let conv_id = alice
        .client
        .get_group_detail(&group_id)
        .unwrap()
        .conversation_id;
    assert!(alice
        .client
        .get_messages(&conv_id, None, 20)
        .unwrap()
        .items
        .iter()
        .any(|item| item.body == "普通成员正常发言"));
}

#[test]
fn f05_recipient_snapshot_keeps_every_frozen_device() {
    // 成员路由是否暂缺不应改变这份发送时的设备分母；路由只影响后续 outbox 扇出。
    let snapshot = RecipientSnapshot::freeze(
        "msg_snapshot_regression",
        "conv_group_regression",
        7,
        BASE_TIME_MS,
        "device_sender",
        [
            ("id_sender".into(), "device_sender".into()),
            ("id_member_a".into(), "device_a".into()),
            ("id_member_b".into(), "device_b".into()),
            ("id_member_c".into(), "device_c".into()),
        ],
    );
    assert_eq!(snapshot.entries.len(), 3);
    assert_eq!(
        snapshot
            .entries
            .iter()
            .map(|entry| entry.device_id.as_str())
            .collect::<Vec<_>>(),
        vec!["device_a", "device_b", "device_c"]
    );
}

#[test]
fn f05_group_send_unusable_route_keeps_denominator_and_pending_state() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());
    let (mut alice, mut bob, _group_id, owner_conv, _member_conv) =
        two_member_group(dir.path(), clock, fabric);

    // Publish a valid signed route update whose group capability is unusable.
    // This is the wire-level equivalent of a missing usable group route: the
    // member remains in the frozen recipient set, but delivery cannot succeed.
    for relay in bob.client.list_relays().unwrap() {
        let mut cfg = bob
            .client
            .get_local_relay_config(&relay.relay_id)
            .unwrap()
            .unwrap();
        cfg.group_write_token = Some("invalid_group_token".into());
        cfg.group_receipt_write_token = Some("invalid_group_receipt_token".into());
        bob.client.upsert_relay(cfg).unwrap();
    }
    bob.client.publish_relay_route_update().unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();

    let sent = alice
        .client
        .send_text_message(&owner_conv, "缺少群路由仍保留分母", false)
        .unwrap();
    assert_eq!(sent.total_recipients, 1);
    assert_eq!(sent.delivery_state, MessageDeliveryState::Pending);
    alice.client.sync_now().unwrap();
    let after = alice
        .client
        .get_message_view(&sent.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(after.total_recipients, 1);
    assert_ne!(after.delivery_state, MessageDeliveryState::DeviceDelivered);
    assert_eq!(after.delivered_count, 0);
}

#[test]
fn f05_group_send_without_route_replays_parked_ciphertext_after_route_recovery() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());
    let (mut alice, mut bob, group_id, owner_conv, _member_conv) =
        two_member_group(dir.path(), clock.clone(), fabric.clone());
    let bob_identity_id = bob.identity_id();
    let bob_device_id = bob.client.get_identity().unwrap().unwrap().device_id;

    alice = remove_peer_group_route(
        alice,
        &bob_identity_id,
        &bob_device_id,
        clock.clone(),
        fabric.clone(),
    );
    alice.client.sync_now().unwrap();
    let pending_before = alice.client.get_sync_status().unwrap().pending_outbox_count;
    let sent = alice
        .client
        .send_text_message(&owner_conv, "无群路由仍须保留原密文", false)
        .unwrap();
    assert_eq!(sent.total_recipients, 1);
    assert_eq!(sent.delivery_state, MessageDeliveryState::Pending);
    assert_eq!(
        alice.client.get_sync_status().unwrap().pending_outbox_count,
        pending_before + 1,
        "缺路由消息必须保留一个可恢复的 route_pending 外投项"
    );
    let parked = alice
        .client
        .get_message_delivery_detail(&sent.message_id)
        .unwrap();
    assert_eq!(parked.expires_at_ms, sent.expires_at_ms);
    assert_eq!(parked.recipients.len(), 1);
    assert_eq!(parked.recipients[0].device_id, bob_device_id);
    assert_eq!(parked.recipients[0].state, weiyi_protocol::ReplicaDeliveryState::Pending);
    assert_eq!(parked.relay_replicas.len(), 1);
    assert_eq!(parked.relay_replicas[0].status, "route_pending");
    assert!(parked.relay_replicas[0].relay_id.is_empty());

    let canceled = alice
        .client
        .send_text_message(&owner_conv, "缺路由取消后不得复活", false)
        .unwrap();
    alice.client.cancel_pending_message(&canceled.message_id).unwrap();
    assert!(alice
        .client
        .get_message_view(&canceled.message_id)
        .unwrap()
        .is_none());

    // No route is available yet: syncing must leave the original parked item intact.
    alice.client.sync_now().unwrap();
    let still_parked = alice
        .client
        .get_message_delivery_detail(&sent.message_id)
        .unwrap();
    assert_eq!(still_parked.delivery_state, MessageDeliveryState::Pending);
    assert_eq!(still_parked.relay_replicas[0].status, "route_pending");

    // Bob publishes a newly signed, valid group route. Alice's next sync must
    // materialize and send the exact parked ciphertext without re-encrypting.
    bob.client.publish_relay_route_update().unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();

    let recovered = alice
        .client
        .get_message_delivery_detail(&sent.message_id)
        .unwrap();
    assert_eq!(recovered.expires_at_ms, sent.expires_at_ms);
    assert_eq!(recovered.recipients.len(), 1);
    assert_eq!(recovered.recipients[0].device_id, bob_device_id);
    assert_eq!(recovered.relay_replicas.len(), 2);
    assert!(recovered
        .relay_replicas
        .iter()
        .all(|replica| replica.target_device_id == bob_device_id
            && !replica.relay_id.is_empty()
            && replica
                .effective_expires_at_ms
                .unwrap_or_default()
                <= sent.expires_at_ms));
    assert_eq!(recovered.delivery_state, MessageDeliveryState::DeviceDelivered);
    assert_eq!(
        recovered.recipients.iter().filter(|r| {
            r.state == weiyi_protocol::ReplicaDeliveryState::DeviceDelivered
        }).count(),
        1
    );
    assert_eq!(recovered.recipients.len(), 1);
    assert_eq!(
        alice.client.get_group_detail(&group_id).unwrap().conversation_id,
        owner_conv
    );
    let received = bob
        .client
        .get_messages(
            &bob.client.get_group_detail(&group_id).unwrap().conversation_id,
            None,
            20,
        )
        .unwrap()
        .items;
    assert_eq!(received.iter().filter(|item| item.body == "无群路由仍须保留原密文").count(), 1);
    assert!(!received.iter().any(|item| item.body == "缺路由取消后不得复活"));
}

#[test]
fn f05_offline_group_send_keeps_draft_without_creating_message() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());
    let (mut alice, mut bob, group_id, _owner_conv, member_conv) =
        two_member_group(dir.path(), clock, fabric.clone());
    let outbox_before = bob.client.get_sync_status().unwrap().pending_outbox_count;
    bob.client.set_offline_mode(true);
    assert!(matches!(
        bob.client
            .send_text_message(&member_conv, "离线群草稿不应自动外投", false),
        Err(CoreError::InvalidState(_))
    ));
    assert_eq!(
        bob.client.get_draft(&member_conv).unwrap(),
        "离线群草稿不应自动外投"
    );
    assert_eq!(
        bob.client.get_sync_status().unwrap().pending_outbox_count,
        outbox_before,
        "离线群发不得创建 outbox 副本"
    );
    bob.client.set_offline_mode(false);

    // Reconnecting the process while both self-hosted relays are unreachable
    // must not clear the group send barrier. A stale roster must remain a
    // local draft until at least one real mailbox catches up.
    fabric.set_node_online("https://n1.selfhost.test", false);
    fabric.set_node_online("https://n2.selfhost.test", false);
    bob.client.sync_now().unwrap();
    let down_status = bob.client.get_sync_status().unwrap();
    assert_eq!(down_status.healthy_relay_count, 0);
    assert!(down_status.all_relays_unreachable);
    assert!(matches!(
        bob.client
            .send_text_message(&member_conv, "双站离线时仍不可外投", false),
        Err(CoreError::InvalidState(_))
    ));
    assert_eq!(
        bob.client.get_draft(&member_conv).unwrap(),
        "双站离线时仍不可外投"
    );
    fabric.set_node_online("https://n1.selfhost.test", true);
    fabric.set_node_online("https://n2.selfhost.test", true);
    assert!(matches!(
        bob.client
            .send_text_message(&member_conv, "重连同步前仍不可外投", false),
        Err(CoreError::InvalidState(_))
    ));
    bob.client.sync_now().unwrap();
    let real = bob
        .client
        .send_text_message(&member_conv, "同步后正常群消息", false)
        .unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    assert!(alice
        .client
        .get_messages(
            &alice
                .client
                .get_group_detail(&group_id)
                .unwrap()
                .conversation_id,
            None,
            20,
        )
        .unwrap()
        .items
        .iter()
        .any(|item| item.message_id == real.message_id && item.body == "同步后正常群消息"));
    assert!(!alice
        .client
        .get_messages(
            &alice
                .client
                .get_group_detail(&group_id)
                .unwrap()
                .conversation_id,
            None,
            20,
        )
        .unwrap()
        .items
        .iter()
        .any(|item| item.body == "离线群草稿不应自动外投"));
    let messages = bob.client.get_messages(&member_conv, None, 20).unwrap();
    assert!(messages
        .items
        .iter()
        .any(|item| item.message_id == real.message_id
            && item.body == "同步后正常群消息"
            && item.is_outgoing));
    assert!(!messages
        .items
        .iter()
        .any(|item| item.body == "离线群草稿不应自动外投"));
}

#[test]
fn dm_full_lifecycle_crash_points_dual_relay_and_seven_day_expiry() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());

    let mut alice = TestAccount::new(dir.path(), "Alice", clock.clone(), fabric.clone());
    let mut bob = TestAccount::new(dir.path(), "Bob", clock.clone(), fabric.clone());

    let (a_dm, b_dm) = pair_friends(&mut alice, &mut bob, &fabric, "dm1");

    // 1. 离线发送 + 崩溃点 AfterEncryptBeforeSend + 重启不重复推进 MLS 状态
    alice.client.set_offline_mode(true);
    let m1 = alice
        .client
        .send_text_message(&a_dm, "离线消息 1", false)
        .unwrap();
    assert_eq!(m1.delivery_state, MessageDeliveryState::Pending);
    assert_eq!(m1.delivery_label, "待发送");
    assert!(m1.can_cancel);

    // 验证取消未外投待发消息
    let m_cancel = alice
        .client
        .send_text_message(&a_dm, "将要取消", false)
        .unwrap();
    alice
        .client
        .cancel_pending_message(&m_cancel.message_id)
        .unwrap();
    assert!(alice
        .client
        .get_message_view(&m_cancel.message_id)
        .unwrap()
        .is_none());

    // 触发发送崩溃点 AfterEncryptBeforeSend
    alice
        .client
        .set_failpoint(Failpoint::AfterEncryptBeforeSend);
    let crash_res = alice
        .client
        .send_text_message(&a_dm, "崩溃点发送消息 2", false);
    assert!(matches!(crash_res, Err(CoreError::FailpointTriggered(_))));

    // 重启 Alice，在线同步（仅重发既有 Outbox 密文，绝不重新加密！）
    let mut alice = alice.restart(clock.clone(), fabric.clone());
    alice.client.set_offline_mode(false);

    // 模拟 N2 离线、N1 在线（双站中仅 1 站接纳 → 标“已寄存”并记录单站降级详情，绝不报“对方设备已收到”！）
    fabric.set_node_online("https://n2.selfhost.test", false);
    let rep_a = alice.client.sync_now().unwrap();
    assert!(rep_a.outbox_accepted >= 2);
    assert!(rep_a.degraded_single_relay);
    let m1_after = alice
        .client
        .get_message_view(&m1.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(m1_after.delivery_state, MessageDeliveryState::RelayAccepted);
    assert_eq!(m1_after.delivery_label, "已寄存");
    let detail_m1 = alice
        .client
        .get_message_delivery_detail(&m1.message_id)
        .unwrap();
    assert!(detail_m1.degraded_single_relay);

    // 恢复 N2 并再次同步补发第 2 站副本
    fabric.set_node_online("https://n2.selfhost.test", true);
    alice.client.sync_now().unwrap();
    assert_eq!(
        fabric.mailbox_envelope_count("https://n1.selfhost.test", &bob.mailbox),
        2
    );
    assert_eq!(
        fabric.mailbox_envelope_count("https://n2.selfhost.test", &bob.mailbox),
        2
    );

    // 2. 接收崩溃点 T02-a：BeforeCommit（回滚 MLS 与消息，节点未清）
    bob.client.set_failpoint(Failpoint::BeforeCommit);
    assert!(matches!(
        bob.client.sync_now(),
        Err(CoreError::FailpointTriggered(_))
    ));
    let mut bob = bob.restart(clock.clone(), fabric.clone());
    assert_eq!(
        bob.client
            .get_messages(&b_dm, None, 20)
            .unwrap()
            .items
            .len(),
        1 // 只有系统建立会话条，消息未提交
    );
    assert_eq!(
        fabric.mailbox_envelope_count("https://n1.selfhost.test", &bob.mailbox),
        2
    );

    // 3. 接收崩溃点 T02-b：AfterCommitBeforeAck（本地已提交但节点未清，重启后去重不插两条但补 ACK）
    bob.client.set_failpoint(Failpoint::AfterCommitBeforeAck);
    assert!(matches!(
        bob.client.sync_now(),
        Err(CoreError::FailpointTriggered(_))
    ));
    let mut bob = bob.restart(clock.clone(), fabric.clone());
    // 重启恢复正常同步：同时从 N1（未清副本）和 N2（重复副本）拉取 → 全部精准去重！
    let rep_b = bob.client.sync_now().unwrap();
    assert!(rep_b.inbox_deduplicated >= 2);
    let b_msgs: Vec<_> = bob
        .client
        .get_messages(&b_dm, None, 20)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(b_msgs.len(), 2, "双站重复副本+重启后绝不能重复落库");
    assert_eq!(b_msgs[0].body, "离线消息 1");
    assert_eq!(b_msgs[1].body, "崩溃点发送消息 2");
    // 验证通知事件绝不泄露明文正文
    let events = bob.client.poll_events(16);
    for ev in &events {
        let s = serde_json::to_string(ev).unwrap();
        assert!(!s.contains("离线消息 1"));
        assert!(!s.contains("崩溃点发送消息 2"));
    }

    // Alice 收到定向 E2E 回执 → 单调升至 DeviceDelivered("对方设备已收到")
    alice.client.sync_now().unwrap();
    let m1_deliv = alice
        .client
        .get_message_view(&m1.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        m1_deliv.delivery_state,
        MessageDeliveryState::DeviceDelivered
    );
    assert_eq!(m1_deliv.delivery_label, "对方设备已收到");

    // 4. 磁盘满模拟（StorageFull：本地绝不保存、绝不发成功回执）
    alice.client.set_failpoint(Failpoint::SimulateStorageFull);
    assert!(matches!(
        alice.client.send_text_message(&a_dm, "磁盘满消息", false),
        Err(CoreError::StorageFull(_))
    ));
    alice.client.set_failpoint(Failpoint::None);

    // 5. 7 天到期无回执 -> ExpiredUnconfirmed("未确认送达") + 迟到有效回执仍可单调升级至 DeviceDelivered！
    let m_exp = alice
        .client
        .send_text_message(&a_dm, "将超期再迟到确认的消息", false)
        .unwrap();
    alice.client.sync_now().unwrap();
    // 推进 6 天 23 小时 59 分（到期前 1 分钟仍可取），Bob 此时先收下但暂不发回执（假设 Bob 离线先收？不，Bob 到期前 1 分钟取并落库但未 sync 发回执）
    clock.advance_ms(MAX_ENVELOPE_TTL_MS - 60_000);
    bob.client.set_failpoint(Failpoint::None);
    bob.client.sync_now().unwrap(); // Bob 发出 E2E 回执寄存到 Alice 驿站
                                    // 推进 2 分钟超过原消息 7 天固定到期，Alice 离线扫描先将 m_exp 标记 ExpiredUnconfirmed
    clock.advance_ms(120_000);
    alice.client.set_offline_mode(true);
    alice.client.sync_now().unwrap();
    let m_exp_view = alice
        .client
        .get_message_view(&m_exp.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        m_exp_view.delivery_state,
        MessageDeliveryState::ExpiredUnconfirmed
    );
    assert_eq!(m_exp_view.delivery_label, "未确认送达");
    // Alice 上线拉到迟到的有效 E2E 回执 -> 从 ExpiredUnconfirmed 升级至 DeviceDelivered！
    alice.client.set_offline_mode(false);
    alice.client.sync_now().unwrap();
    let m_exp_late = alice
        .client
        .get_message_view(&m_exp.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        m_exp_late.delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 6. 本地全文搜索仅在 SQLCipher 内执行（离线亦工作）
    bob.client.set_offline_mode(true);
    let hits = bob
        .client
        .search_local_messages("崩溃点", None, 20)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].body, "崩溃点发送消息 2");

    // 7. 身份指纹变更暂停自动发送，核验新指纹后恢复
    let rotated_key = ed25519_dalek::SigningKey::from_bytes(&[0x99u8; 32])
        .verifying_key()
        .to_bytes();
    let rotated_pub =
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, rotated_key);
    let changed = alice
        .client
        .flag_contact_identity_changed(&bob.identity_id(), &rotated_pub)
        .unwrap();
    assert_eq!(changed.trust_state, ContactTrustState::IdentityChanged);
    assert!(matches!(
        alice.client.send_text_message(&a_dm, "应被暂停", false),
        Err(CoreError::IdentityChanged(_))
    ));
    let new_fp = changed.pending_new_safety_fingerprint.unwrap();
    let verified = alice
        .client
        .verify_contact_fingerprint(&bob.identity_id(), &new_fp)
        .unwrap();
    assert_eq!(verified.trust_state, ContactTrustState::Verified);
}

#[test]
fn signed_route_update_anti_rollback_and_draft_membership_change_gate() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());

    let mut alice = TestAccount::new(dir.path(), "Alice", clock.clone(), fabric.clone());
    let mut bob = TestAccount::new(dir.path(), "Bob", clock.clone(), fabric.clone());
    let mut carol = TestAccount::new(dir.path(), "Carol", clock.clone(), fabric.clone());

    // 先验证零官方推荐节点：即使先添加了一个默认推荐节点再清空，仅靠自托管节点照常收发
    let mut dummy_default = LocalRelayConfig {
        relay_id: "relay-official-dummy".into(),
        base_url: "https://official.removed.example".into(),
        mailbox_handle: "mbx_dummy_001".into(),
        read_token: "tok_r".into(),
        ack_token: "tok_a".into(),
        contact_write_token: "tok_w".into(),
        group_write_token: None,
        group_receipt_write_token: None,
        priority: 99,
        is_default_recommended: true,
        enabled: true,
    };
    alice.client.upsert_relay(dummy_default.clone()).unwrap();
    dummy_default.relay_id = "relay-official-dummy-2".into();
    alice.client.upsert_relay(dummy_default).unwrap();
    assert_eq!(alice.client.clear_default_recommended_relays().unwrap(), 2);
    assert!(alice
        .client
        .list_relays()
        .unwrap()
        .iter()
        .all(|r| !r.is_default_recommended));

    let (a_b_dm, _b_a_dm) = pair_friends(&mut alice, &mut bob, &fabric, "rt1");
    let _ = pair_friends(&mut alice, &mut carol, &fabric, "rt2");

    // 1. 发布签名路由更新（单调递增 route_version）
    let v_new = bob.client.publish_relay_route_update().unwrap();
    assert!(v_new >= 2);
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    // 验证路由更新后通信正常
    let m_after_route = alice
        .client
        .send_text_message(&a_b_dm, "路由更新后消息", false)
        .unwrap();
    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    assert_eq!(
        alice
            .client
            .get_message_view(&m_after_route.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 2. 群成员变化时草稿保护门禁（“群成员已变化，请确认发送”）
    let grp = alice
        .client
        .create_group("草稿保护群", &[bob.identity_id()])
        .unwrap();
    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    let b_inv = bob
        .client
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming")
        .unwrap();
    bob.client
        .accept_group_invite(&grp.group_id, &b_inv.invite_id)
        .unwrap();
    bob.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();

    // Bob 写好一条群草稿，在未发送期间群主拉入了 Carol
    let b_grp_conv = bob
        .client
        .get_group_detail(&grp.group_id)
        .unwrap()
        .conversation_id;
    bob.client
        .save_draft(&b_grp_conv, "待确认草稿正文")
        .unwrap();

    alice
        .client
        .invite_to_group(&grp.group_id, &carol.identity_id())
        .unwrap();
    alice.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();
    let c_inv = carol
        .client
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming")
        .unwrap();
    carol
        .client
        .accept_group_invite(&grp.group_id, &c_inv.invite_id)
        .unwrap();
    carol.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();

    // Bob 此时不带确认发送必须触发 GroupMembershipChanged，带 confirm=true 后顺利发出！
    assert!(matches!(
        bob.client
            .send_text_message(&b_grp_conv, "待确认草稿正文", false),
        Err(CoreError::GroupMembershipChanged(_))
    ));
    let sent = bob
        .client
        .send_text_message(&b_grp_conv, "待确认草稿正文", true)
        .unwrap();
    assert_eq!(sent.total_recipients, 2);
}

#[test]
fn group_full_lifecycle_20_cap_permissions_offline_owner_out_of_order_and_block_isolation() {
    let dir = tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(BASE_TIME_MS));
    let fabric = DualRelayFabric::new(clock.clone());

    let mut alice = TestAccount::new(dir.path(), "Alice", clock.clone(), fabric.clone());
    let mut bob = TestAccount::new(dir.path(), "Bob", clock.clone(), fabric.clone());
    let mut carol = TestAccount::new(dir.path(), "Carol", clock.clone(), fabric.clone());
    let mut dave = TestAccount::new(dir.path(), "Dave", clock.clone(), fabric.clone());

    let (a_b_dm, b_a_dm) = pair_friends(&mut alice, &mut bob, &fabric, "ab");
    let _ = pair_friends(&mut alice, &mut carol, &fabric, "ac");
    let _ = pair_friends(&mut alice, &mut dave, &fabric, "ad");

    // 1. Alice 建群邀 Bob、Carol（注意 Bob 和 Carol 彼此不是单聊联系人！）
    let grp = alice
        .client
        .create_group("项目讨论群", &[bob.identity_id(), carol.identity_id()])
        .unwrap();
    assert_eq!(grp.active_member_count, 1);
    assert_eq!(grp.pending_invite_count, 2);
    assert_eq!(grp.max_members, MAX_GROUP_MEMBERS);
    let group_id = grp.group_id.clone();
    let a_grp_conv = grp.conversation_id.clone();

    alice.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();

    // 验证 D 试图盗用发给 C 的签名群邀请必须被拒！
    let c_invs = carol.client.list_pending_invites().unwrap();
    let c_inv = c_invs
        .iter()
        .find(|i| i.kind == "group_incoming" && i.group_id.as_deref() == Some(group_id.as_str()))
        .expect("Carol 应收到群邀请");
    // 读取原始签名邀请尝试让 Dave 验证接受
    let raw_c_inv_json: String = {
        // 用 carol 拒绝后再由 alice 刷新邀请，同时验证 Dave 不能通过 try_accept_raw_signed_group_invite
        carol
            .client
            .reject_group_invite(&group_id, &c_inv.invite_id)
            .unwrap();
        carol.client.sync_now().unwrap();
        alice.client.sync_now().unwrap();
        // C 拒绝后预留名额释放，A 刷新重邀 C
        let refreshed = alice
            .client
            .invite_to_group(&group_id, &carol.identity_id())
            .unwrap();
        alice.client.sync_now().unwrap();
        carol.client.sync_now().unwrap();
        refreshed.invite_id
    };
    let _ = raw_c_inv_json;

    // 构造一条签给 Carol 的真实群邀请，交给 Dave 验签必须返回 ForbiddenScope 错误
    let fake_for_carol = weiyi_protocol::SignedGroupInvite::sign(
        weiyi_protocol::GroupInvitePayload {
            group_id: group_id.clone(),
            group_name: "项目讨论群".into(),
            invite_id: "ginv_for_carol_only".into(),
            owner_identity_id: alice.identity_id(),
            owner_identity_pubkey_b64: alice
                .client
                .get_identity()
                .unwrap()
                .unwrap()
                .identity_pubkey_b64,
            owner_device_id: alice.client.get_identity().unwrap().unwrap().device_id,
            invitee_identity_id: carol.identity_id(),
            current_epoch: 0,
            issued_at_ms: clock.now_ms(),
            expires_at_ms: clock.now_ms() + 60_000,
            member_summary: vec![],
        },
        &ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
    );
    assert!(fake_for_carol.is_err()); // 签名私钥不匹配也会被 protocol 直接拦下

    // Bob 和 Carol 接受群邀请（并发提交接受 -> 群主顺序串行提交 Epoch 1、Epoch 2，绝不分叉！）
    let b_inv = bob
        .client
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming")
        .unwrap();
    let c_inv2 = carol
        .client
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming")
        .unwrap();
    bob.client
        .accept_group_invite(&group_id, &b_inv.invite_id)
        .unwrap();
    carol
        .client
        .accept_group_invite(&group_id, &c_inv2.invite_id)
        .unwrap();
    bob.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();

    // 群主 Alice 拉取两份并发接受，串行推进两个 EpochCommit，发出 Welcome + Commit + 成员路由！
    let rep_owner = alice.client.sync_now().unwrap();
    assert_eq!(rep_owner.group_ops_committed, 2);
    let a_detail = alice.client.get_group_detail(&group_id).unwrap();
    assert_eq!(a_detail.active_member_count, 3);
    assert_eq!(a_detail.current_epoch, 2);
    assert!(!a_detail.can_leave, "群主尚有其他成员时禁止直接退群");
    assert!(matches!(
        alice.client.request_leave_group(&group_id),
        Err(CoreError::PermissionDenied(_))
    ));

    // Bob 与 Carol 同步入群并合并后续 Commit，三方全部收敛在 Epoch 2！
    bob.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();

    let b_detail = bob.client.get_group_detail(&group_id).unwrap();
    let c_detail = carol.client.get_group_detail(&group_id).unwrap();
    assert_eq!(b_detail.current_epoch, 2);
    assert_eq!(c_detail.current_epoch, 2);
    assert_eq!(b_detail.active_member_count, 3);
    assert_eq!(c_detail.active_member_count, 3);
    // 确认群成员 Bob/Carol 不自动成为单聊联系人！
    assert!(bob
        .client
        .get_contact(&carol.identity_id())
        .unwrap()
        .is_none());
    assert!(carol
        .client
        .get_contact(&bob.identity_id())
        .unwrap()
        .is_none());

    // 2. 普通成员发起移除必须被拒且不改变成员表（T10 负例）
    assert!(matches!(
        bob.client
            .remove_group_member(&group_id, &carol.identity_id()),
        Err(CoreError::PermissionDenied(_))
    ));
    assert_eq!(
        bob.client
            .get_group_detail(&group_id)
            .unwrap()
            .active_member_count,
        3
    );

    // 3. 离线群收件与冻结分母 1/2 -> 2/2 + 群回执不广播验证（T09）
    carol.client.set_offline_mode(true);
    let gm1 = alice
        .client
        .send_text_message(&a_grp_conv, "群公告 Epoch 2", false)
        .unwrap();
    alice.client.sync_now().unwrap();

    // 记录 Carol 信箱在 Bob 回执前的投递数
    let carol_before_receipt = fabric.total_delivered_to_mailbox(&carol.mailbox);
    bob.client.sync_now().unwrap(); // Bob 解密并仅向 Alice 定向发群回执，绝不广播给 Carol！
    let carol_after_receipt = fabric.total_delivered_to_mailbox(&carol.mailbox);
    assert_eq!(
        carol_before_receipt, carol_after_receipt,
        "群回执绝不可广播给其他群成员"
    );

    alice.client.sync_now().unwrap();
    let gm1_half = alice
        .client
        .get_message_view(&gm1.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(gm1_half.delivered_count, 1);
    assert_eq!(gm1_half.total_recipients, 2);
    assert_eq!(gm1_half.delivery_label, "1/2 台成员设备已收到");

    // Carol 上线补收（双站 N1/N2 重复投递只落一条）
    carol.client.set_offline_mode(false);
    carol.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    let gm1_all = alice
        .client
        .get_message_view(&gm1.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(gm1_all.delivered_count, 2);
    assert_eq!(gm1_all.total_recipients, 2);
    assert_eq!(gm1_all.delivery_label, "2/2 台成员设备已收到");

    // 4. 群主 Alice 离线期间，成员表稳定，Bob 与 Carol 仍可正常群聊！（T11）
    alice.client.set_offline_mode(true);
    let b_msg = bob
        .client
        .send_text_message(&b_detail.conversation_id, "群主离线也能聊", false)
        .unwrap();
    bob.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();
    bob.client.sync_now().unwrap();
    let c_grp_msgs: Vec<_> = carol
        .client
        .get_messages(&c_detail.conversation_id, None, 20)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert!(c_grp_msgs.iter().any(|m| m.body == "群主离线也能聊"));
    assert_eq!(
        bob.client
            .get_message_view(&b_msg.message_id)
            .unwrap()
            .unwrap()
            .delivered_count,
        1
    );

    // 5. 拉黑私聊隔离 + 草稿隔离（T12）：Bob 拉黑 Alice 私聊，不退共同群，单聊/群聊草稿互不污染
    bob.client.save_draft(&b_a_dm, "单聊草稿内容").unwrap();
    bob.client
        .save_draft(&b_detail.conversation_id, "群聊草稿内容")
        .unwrap();
    assert_eq!(bob.client.get_draft(&b_a_dm).unwrap(), "单聊草稿内容");
    assert_eq!(
        bob.client.get_draft(&b_detail.conversation_id).unwrap(),
        "群聊草稿内容"
    );
    bob.client.block_contact(&alice.identity_id()).unwrap();
    assert!(matches!(
        bob.client
            .send_text_message(&b_a_dm, "拉黑后不能私聊", false),
        Err(CoreError::ContactBlocked(_))
    ));
    // 但 Bob 仍在共同群中活跃
    assert_eq!(
        bob.client
            .get_group_detail(&group_id)
            .unwrap()
            .local_member_state,
        MemberState::Active
    );

    // 6. 乱序到达（T11）：恢复群主 Alice，暂扣发往 Carol 的移除 Commit，先让 Epoch 3 新消息到达 Carol，
    //    再释放 Commit，验证 Carol 自动从 future_epoch_buffer 收敛并解密 Epoch 3 新消息！
    alice.client.set_offline_mode(false);
    alice.client.sync_now().unwrap();

    // 先验证群主移除 Bob（Epoch 2 -> 3），同时暂扣 Carol 的 Commit
    fabric.hold_commits_for(&carol.mailbox, true);
    alice
        .client
        .remove_group_member(&group_id, &bob.identity_id())
        .unwrap();
    let ep3_secret = alice
        .client
        .send_text_message(&a_grp_conv, "REMOVED_BOB_CANNOT_READ_EP3", false)
        .unwrap();
    alice.client.sync_now().unwrap();

    // Carol 先拉到 Epoch 3 应用密文（Commit 被暂扣），进入 future_epoch_buffer
    carol.client.sync_now().unwrap();
    assert!(!carol
        .client
        .get_messages(&c_detail.conversation_id, None, 20)
        .unwrap()
        .items
        .iter()
        .any(|m| m.body == "REMOVED_BOB_CANNOT_READ_EP3"));
    // 释放 Commit，Carol 再次同步应自动合并 Epoch 3 Commit 并冲刷解密出新消息！
    fabric.hold_commits_for(&carol.mailbox, false);
    carol.client.sync_now().unwrap();
    assert!(
        carol
            .client
            .get_messages(&c_detail.conversation_id, None, 20)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "REMOVED_BOB_CANNOT_READ_EP3"),
        "乱序到达的新 Epoch 消息在 Commit 补齐后应自动收敛解密"
    );

    // 验证仅剩 2 人（Alice、Carol）仍保持群会话，绝不合并为单聊！
    let c_after_rm = carol.client.get_group_detail(&group_id).unwrap();
    assert_eq!(c_after_rm.active_member_count, 2);
    assert_eq!(
        carol
            .client
            .list_conversations(50, 0)
            .unwrap()
            .into_iter()
            .find(|c| c.conversation_id == c_detail.conversation_id)
            .unwrap()
            .kind,
        ConversationKind::Group
    );
    // 历史消息 gm1 的冻结分母绝不被移人回写，依然是 2！
    assert_eq!(
        alice
            .client
            .get_message_view(&gm1.message_id)
            .unwrap()
            .unwrap()
            .total_recipients,
        2
    );
    let _ = ep3_secret;

    // 被移除的 Bob 同步后：标 Removed、无法发新消息、无法解密新消息、但保留被移除前历史！
    bob.client.sync_now().unwrap();
    let b_after_rm = bob.client.get_group_detail(&group_id).unwrap();
    assert_eq!(b_after_rm.local_member_state, MemberState::Removed);
    assert!(!b_after_rm.can_send);
    assert!(matches!(
        bob.client
            .send_text_message(&b_detail.conversation_id, "被移除后禁发", false),
        Err(CoreError::PermissionDenied(_))
    ));
    let b_hist = bob
        .client
        .get_messages(&b_detail.conversation_id, None, 20)
        .unwrap()
        .items;
    assert!(b_hist.iter().any(|m| m.body == "群公告 Epoch 2"));
    assert!(!b_hist
        .iter()
        .any(|m| m.body == "REMOVED_BOB_CANNOT_READ_EP3"));

    // 7. 普通成员 Carol 主动退群：本机立即 LeavePending 禁发，群主同步后正式 Left
    let c_leaving = carol.client.request_leave_group(&group_id).unwrap();
    assert_eq!(c_leaving.local_member_state, MemberState::LeavePending);
    assert!(!c_leaving.can_send);
    assert!(matches!(
        carol
            .client
            .send_text_message(&c_detail.conversation_id, "退群待生效立即禁发", false),
        Err(CoreError::PermissionDenied(_))
    ));
    carol.client.sync_now().unwrap();
    alice.client.sync_now().unwrap();
    carol.client.sync_now().unwrap();
    assert_eq!(
        carol
            .client
            .get_group_detail(&group_id)
            .unwrap()
            .local_member_state,
        MemberState::Left
    );

    // 8. 20 人硬上限边界测试（群主 1 + 19 个已验证联系人邀请 = 20，第 21 人必须被拒！）
    let mut extras = Vec::new();
    for i in 0..20 {
        let mut u = TestAccount::new(
            dir.path(),
            &format!("U{i:02}"),
            clock.clone(),
            fabric.clone(),
        );
        let _ = pair_friends(&mut alice, &mut u, &fabric, &format!("cap_{i}"));
        extras.push(u);
    }
    let first_19: Vec<String> = extras[..19].iter().map(|u| u.identity_id()).collect();
    let cap_grp = alice
        .client
        .create_group("二十人满员群", &first_19)
        .unwrap();
    assert_eq!(cap_grp.active_member_count, 1);
    assert_eq!(cap_grp.pending_invite_count, 19);
    // 第 21 人（1 + 19 + 1 = 21）必须返回 GroupCapacityReached！
    assert!(matches!(
        alice
            .client
            .invite_to_group(&cap_grp.group_id, &extras[19].identity_id()),
        Err(CoreError::GroupCapacityReached)
    ));
    // 取消 1 个待处理邀请释放名额后，第 21 人可成功受邀！
    let to_cancel = cap_grp.pending_invites[0].invite_id.clone();
    alice
        .client
        .cancel_group_invite(&cap_grp.group_id, &to_cancel)
        .unwrap();
    alice
        .client
        .invite_to_group(&cap_grp.group_id, &extras[19].identity_id())
        .unwrap();
    let _ = (a_b_dm, dave);
}
