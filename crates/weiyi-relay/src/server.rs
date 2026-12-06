//! 独立驿站运行时启动器（支持 HTTPS rustls 与本地测试 HTTP 双模式、启动清理、后台周期回收与优雅停机）。

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use hyper::Request;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoConnBuilder;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};
use tower::ServiceExt;
use weiyi_protocol::capability::{
    sign_capability_token, CapabilityClaims, RelaySigningKey, RevocationEntry,
};
use weiyi_protocol::error::ProtocolError;
use weiyi_protocol::wire::validate_relay_clock;

use crate::clock::Clock;
use crate::config::{ConfigError, RelayConfig};
use crate::http::{build_router, RelayState};
use crate::metrics::{MetricsSnapshot, RelayMetrics};
use crate::ratelimit::RateLimiter;
use crate::storage::{ReclaimReport, RelayStorage, StorageError, StorageHealthSnapshot};
use crate::tls::{build_tls_acceptor, TlsError};

/// 驿站启动或运行错误。
#[derive(Debug, Error)]
pub enum RelayError {
    #[error("配置校验失败: {0}")]
    Config(#[from] ConfigError),
    #[error("存储初始化失败: {0}")]
    Storage(#[from] StorageError),
    #[error("TLS 初始化失败: {0}")]
    Tls(#[from] TlsError),
    #[error("监听端口绑定失败: {0}")]
    Bind(#[from] std::io::Error),
}

/// 已启动的驿站实例句柄（供独立二进制与 `weiyi-e2e` / `weiyi-core` 联调多节点 N1/N2 使用）。
#[derive(Debug)]
pub struct RelayHandle {
    state: Arc<RelayState>,
    local_addr: SocketAddr,
    base_url: String,
    tls_enabled: bool,
    shutdown_tx: watch::Sender<bool>,
    accept_task: Option<JoinHandle<()>>,
    reclaim_task: Option<JoinHandle<()>>,
}

/// 驿站启动入口。
pub struct RelayServer;

impl RelayServer {
    /// 启动一个独立驿站实例：
    /// 1) 校验配置与密钥环；
    /// 2) 打开 SQLite WAL 存储并校验节点归属；
    /// 3) 启动前立即执行一次过期信封与墓碑扫描清理；
    /// 4) 绑定 TCP 监听端口（支持 `127.0.0.1:0` 自动分配端口）并按配置启用 rustls HTTPS 或 HTTP；
    /// 5) 启动后台定时过期回收任务。
    pub async fn start(
        config: RelayConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<RelayHandle, RelayError> {
        config.validate()?;
        let key_ring = config.build_key_ring()?;
        let storage = Arc::new(RelayStorage::open(
            &config.data_dir,
            &config.relay_id,
            config.limits.clone(),
        )?);
        let metrics = Arc::new(RelayMetrics::new());

        // 启动时先扫描清理历史已到期信封与墓碑（若本地时钟可信）
        let startup_now = clock.now_ms();
        if clock.is_trusted() && validate_relay_clock(startup_now).is_ok() {
            let report = storage.reclaim_expired(startup_now)?;
            metrics.record_reclaim(
                report.envelopes_deleted,
                report.tombstones_deleted,
                report.lag_ms,
                startup_now,
            );
            tracing::info!(
                envelopes_reclaimed = report.envelopes_deleted,
                tombstones_reclaimed = report.tombstones_deleted,
                reclaim_lag_ms = report.lag_ms,
                "relay_startup_reclaim_complete"
            );
        } else {
            tracing::warn!("relay_startup_clock_untrusted");
        }

        let tls_acceptor = match &config.tls {
            Some(tls_cfg) => Some(build_tls_acceptor(tls_cfg)?),
            None => None,
        };
        let tls_enabled = tls_acceptor.is_some();

        let listener = TcpListener::bind(config.bind_addr).await?;
        let local_addr = listener.local_addr()?;
        let scheme = if tls_enabled { "https" } else { "http" };
        let base_url = format!("{scheme}://{local_addr}");

        let state = Arc::new(RelayState {
            relay_id: config.relay_id.clone(),
            limits: config.limits.clone(),
            clock: Arc::clone(&clock),
            storage: Arc::clone(&storage),
            key_ring: Arc::new(RwLock::new(key_ring)),
            rate_limiter: Arc::new(RateLimiter::new(config.limits.rate_limit_window_secs)),
            metrics: Arc::clone(&metrics),
        });

        let router = build_router(Arc::clone(&state));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        // 后台周期过期回收任务
        let reclaim_state = Arc::clone(&state);
        let mut reclaim_shutdown = shutdown_rx.clone();
        let reclaim_interval = Duration::from_millis(config.limits.reclaim_interval_ms);
        let reclaim_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(reclaim_interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = reclaim_shutdown.changed() => {
                        if *reclaim_shutdown.borrow() {
                            break;
                        }
                    }
                    _ = ticker.tick() => {
                        let now_ms = reclaim_state.clock.now_ms();
                        if !reclaim_state.clock.is_trusted() || validate_relay_clock(now_ms).is_err() {
                            continue;
                        }
                        let st = Arc::clone(&reclaim_state.storage);
                        if let Ok(Ok(report)) = tokio::task::spawn_blocking(move || st.reclaim_expired(now_ms)).await {
                            reclaim_state.metrics.record_reclaim(
                                report.envelopes_deleted,
                                report.tombstones_deleted,
                                report.lag_ms,
                                now_ms,
                            );
                        }
                    }
                }
            }
        });

        // 网络连接接收循环：使用 JoinSet 追踪活动连接并在停机时全部回收，确保 Windows 下无残留 SQLite 句柄。
        let mut accept_shutdown = shutdown_rx.clone();
        let conn_shutdown_base = shutdown_rx;
        let accept_task = tokio::spawn(async move {
            let mut conns = JoinSet::new();
            loop {
                tokio::select! {
                    _ = accept_shutdown.changed() => {
                        if *accept_shutdown.borrow() {
                            break;
                        }
                    }
                    Some(_) = conns.join_next(), if !conns.is_empty() => {}
                    accept_res = listener.accept() => {
                        let Ok((stream, _peer_addr)) = accept_res else {
                            continue;
                        };
                        let _ = stream.set_nodelay(true);
                        let svc = router.clone();
                        let acceptor = tls_acceptor.clone();
                        let mut conn_rx = conn_shutdown_base.clone();
                        conns.spawn(async move {
                            let hyper_svc = hyper::service::service_fn(move |req: Request<hyper::body::Incoming>| {
                                let svc = svc.clone();
                                async move {
                                    svc.oneshot(req).await
                                }
                            });
                            let builder = AutoConnBuilder::new(TokioExecutor::new());
                            if let Some(tls) = acceptor {
                                let accept_fut = tls.accept(stream);
                                tokio::pin!(accept_fut);
                                let tls_stream = tokio::select! {
                                    _ = conn_rx.changed() => return,
                                    res = &mut accept_fut => match res {
                                        Ok(s) => s,
                                        Err(_) => {
                                            tracing::debug!("relay_tls_handshake_rejected");
                                            return;
                                        }
                                    }
                                };
                                let conn = builder.serve_connection(TokioIo::new(tls_stream), hyper_svc);
                                tokio::pin!(conn);
                                tokio::select! {
                                    _ = conn.as_mut() => {}
                                    _ = conn_rx.changed() => {
                                        conn.as_mut().graceful_shutdown();
                                        let _ = tokio::time::timeout(Duration::from_millis(500), conn).await;
                                    }
                                }
                            } else {
                                let conn = builder.serve_connection(TokioIo::new(stream), hyper_svc);
                                tokio::pin!(conn);
                                tokio::select! {
                                    _ = conn.as_mut() => {}
                                    _ = conn_rx.changed() => {
                                        conn.as_mut().graceful_shutdown();
                                        let _ = tokio::time::timeout(Duration::from_millis(500), conn).await;
                                    }
                                }
                            }
                        });
                    }
                }
            }
            // 停机时等待短暂优雅收尾，超时强制中止空闲 Keep-Alive 连接，释放全部 Arc 引用。
            let drain = async { while conns.join_next().await.is_some() {} };
            if tokio::time::timeout(Duration::from_secs(2), drain)
                .await
                .is_err()
            {
                conns.abort_all();
                while conns.join_next().await.is_some() {}
            }
        });

        Ok(RelayHandle {
            state,
            local_addr,
            base_url,
            tls_enabled,
            shutdown_tx,
            accept_task: Some(accept_task),
            reclaim_task: Some(reclaim_task),
        })
    }
}

impl RelayHandle {
    pub fn relay_id(&self) -> &str {
        &self.state.relay_id
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn is_tls_enabled(&self) -> bool {
        self.tls_enabled
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.state.clock
    }

    pub fn metrics(&self) -> MetricsSnapshot {
        self.state.metrics.snapshot()
    }

    pub fn active_signing_key(&self) -> RelaySigningKey {
        let ring = self
            .state
            .key_ring
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ring.active_key().clone()
    }

    /// 使用本节点当前活跃密钥签发能力令牌（便于测试与 `weiyi-e2e` 自动化联调）。
    pub fn mint_capability_token(
        &self,
        mut claims: CapabilityClaims,
    ) -> Result<String, ProtocolError> {
        let key = self.active_signing_key();
        claims.key_version = key.key_version;
        claims.relay_id = self.state.relay_id.clone();
        sign_capability_token(&claims, &key)
    }

    /// 轮换本节点签名密钥（旧密钥保留用于过渡期验签，直至调用 `retire_signing_key`）。
    pub fn rotate_signing_key(&self, new_key: RelaySigningKey) -> Result<(), ProtocolError> {
        let mut ring = self
            .state
            .key_ring
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ring.rotate(new_key)
    }

    /// 退役指定旧版本签名密钥，使旧版本令牌立即失效。
    pub fn retire_signing_key(&self, version: u32) -> Result<bool, ProtocolError> {
        let mut ring = self
            .state
            .key_ring
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ring.retire_version(version)
    }

    /// 持久化吊销指定能力令牌（重启后仍保持拒收）。
    pub fn revoke_token(&self, entry: &RevocationEntry) -> Result<(), StorageError> {
        self.state.storage.revoke_token(entry)
    }

    /// 持久化提升某信箱指定权限域（`read`/`write`/`ack`/`*`）的最低有效密钥版本。
    pub fn rotate_mailbox_min_key_version(
        &self,
        mailbox_handle: &str,
        scope: &str,
        min_key_version: u32,
    ) -> Result<(), StorageError> {
        let now_ms = self.state.clock.now_ms();
        self.state.storage.rotate_mailbox_min_key_version(
            mailbox_handle,
            scope,
            min_key_version,
            now_ms,
        )
    }

    /// 显式绑定某信箱所属的唯一活动设备。
    pub fn bind_mailbox_device(
        &self,
        mailbox_handle: &str,
        device_id: &str,
    ) -> Result<(), StorageError> {
        let now_ms = self.state.clock.now_ms();
        self.state
            .storage
            .bind_mailbox_device(mailbox_handle, device_id, now_ms)
    }

    /// 立即触发一次同步过期信封与墓碑回收，并更新指标。
    pub fn trigger_reclaim_now(&self) -> Result<ReclaimReport, StorageError> {
        let now_ms = self.state.clock.now_ms();
        let report = self.state.storage.reclaim_expired(now_ms)?;
        self.state.metrics.record_reclaim(
            report.envelopes_deleted,
            report.tombstones_deleted,
            report.lag_ms,
            now_ms,
        );
        Ok(report)
    }

    /// 读取存储层脱敏健康快照。
    pub fn storage_health_snapshot(&self) -> Result<StorageHealthSnapshot, StorageError> {
        self.state
            .storage
            .health_snapshot(self.state.clock.now_ms())
    }

    /// 返回本节点 SQLite 数据库文件路径（供隐私扫描与 T07 断言使用）。
    pub fn db_path(&self) -> &std::path::Path {
        self.state.storage.db_path()
    }

    /// 优雅停止监听、活动连接与后台回收任务，并执行 SQLite WAL TRUNCATE checkpoint。
    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self.accept_task.take() {
            let _ = handle.await;
        }
        if let Some(handle) = self.reclaim_task.take() {
            let _ = handle.await;
        }
        let storage = Arc::clone(&self.state.storage);
        let _ = tokio::task::spawn_blocking(move || storage.checkpoint_wal()).await;
    }
}

impl Drop for RelayHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(handle) = self.accept_task.take() {
            handle.abort();
        }
        if let Some(handle) = self.reclaim_task.take() {
            handle.abort();
        }
    }
}
