//! 内置高并发驿站容量与稳态压测模块（支持内嵌模式、外部 HTTPS 节点压测、恒定速率限速调度及 Windows/Linux 真实 RSS 采样）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::AUTHORIZATION;
use serde::Serialize;
use tokio::sync::Mutex;
use weiyi_protocol::capability::{
    sign_capability_token, CapabilityClaims, CapabilityScope, RelaySigningKey, WriteGrantKind,
};
use weiyi_protocol::constants::{
    MAX_ENVELOPE_TTL_MS, PATH_GET_HEALTH, PATH_GET_INBOX, PATH_POST_ENVELOPES, PATH_POST_RECEIPTS,
    PROTOCOL_VERSION,
};
use weiyi_protocol::wire::{
    GetInboxResponse, HealthResponse, PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest,
};

use crate::clock::{Clock, SystemClock};
use crate::config::{RelayConfig, RelayLimits};
use crate::server::RelayServer;
use crate::tls::ensure_crypto_provider;

/// 压测运行参数（与 `weiyi-e2e` 保持完全字段兼容）。
#[derive(Debug, Clone)]
pub struct BenchOptions {
    /// 目标外部驿站 URL；为空时自动启动内嵌本地驿站实例并指向临时目录。
    pub url: Option<String>,
    pub relay_id: String,
    pub signing_key_hex: Option<String>,
    pub key_version: u32,
    pub ca_cert: Option<PathBuf>,
    pub duration_secs: u64,
    pub workers: usize,
    pub mailboxes: usize,
    pub payload_bytes: usize,
}

/// 压测汇总报告（JSON 可序列化，便于验收报告直接采集）。
#[derive(Debug, Clone, Serialize)]
pub struct BenchReport {
    pub mode: String,
    pub target_url: String,
    pub host_os: String,
    pub host_arch: String,
    pub duration_secs: f64,
    pub nominal_30min_gate_met: bool,
    pub workers: usize,
    pub mailboxes: usize,
    pub payload_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_rate_per_sec: Option<f64>,
    pub completed_cycles: u64,
    pub envelopes_per_sec: f64,
    pub lost_envelopes: u64,
    pub errors: u64,
    pub post_p50_ms: f64,
    pub post_p95_ms: f64,
    pub post_p99_ms: f64,
    pub inbox_p50_ms: f64,
    pub inbox_p95_ms: f64,
    pub inbox_p99_ms: f64,
    pub receipt_p50_ms: f64,
    pub receipt_p95_ms: f64,
    pub receipt_p99_ms: f64,
    pub peak_queued_envelopes: u64,
    pub peak_queued_bytes: u64,
    pub final_rejected_total: u64,
    pub max_reclaim_lag_ms: u64,
    /// 进程峰值驻留内存（KiB；保留旧字段名供既有测试兼容）。
    pub process_rss_kib: Option<u64>,
    /// 进程峰值驻留内存（KiB，Windows PeakWorkingSetSize / Linux VmHWM）。
    pub peak_rss_kib: Option<u64>,
    /// 压测结束时进程当前驻留内存（KiB，Windows WorkingSetSize / Linux VmRSS）。
    pub final_rss_kib: Option<u64>,
    /// 进程峰值驻留内存（MiB）。
    pub peak_rss_mib: Option<f64>,
    /// 进程峰值内存是否处于 512 MiB 目标上限以内。
    pub within_512mib_rss_target: Option<bool>,
}

/// 以全速模式执行完整 `POST /v1/envelopes -> GET /v1/inbox -> POST /v1/receipts` 并发闭环压测。
pub async fn run_benchmark(opts: BenchOptions) -> Result<BenchReport, Box<dyn std::error::Error>> {
    run_benchmark_paced(opts, None).await
}

/// 支持可选目标速率（如 100 并发 + 10 封/秒）的稳态/全速并发闭环压测。
pub async fn run_benchmark_paced(
    opts: BenchOptions,
    target_rate_per_sec: Option<f64>,
) -> Result<BenchReport, Box<dyn std::error::Error>> {
    ensure_crypto_provider();

    let effective_rate = target_rate_per_sec.filter(|r| r.is_finite() && *r > 0.0);

    let mut embedded_handle = None;
    let mut temp_data_dir: Option<PathBuf> = None;

    let (base_url, relay_id, signing_key, mode) = if let Some(url) = opts.url.clone() {
        let key_hex = opts
            .signing_key_hex
            .as_deref()
            .ok_or("压测外部驿站时必须提供 --signing-key-hex")?;
        let raw = hex::decode(key_hex.trim())?;
        let secret: [u8; 32] = raw
            .try_into()
            .map_err(|_| "signing_key_hex 必须是 32 字节（64 位十六进制）")?;
        (
            url.trim_end_matches('/').to_string(),
            opts.relay_id.clone(),
            RelaySigningKey::new(opts.key_version, secret),
            "external".to_string(),
        )
    } else {
        static BENCH_DIR_SEQ: AtomicU64 = AtomicU64::new(1);
        let dir_seq = BENCH_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "weiyi-relay-bench-{}-{}-{}",
            std::process::id(),
            SystemClock::new().now_ms(),
            dir_seq
        ));
        std::fs::create_dir_all(&dir)?;
        let mut cfg = RelayConfig::for_test(&opts.relay_id, dir.clone());
        // 压测内嵌模式放宽单桶限流以便测量真实存储与网络稳态表现
        cfg.limits = RelayLimits {
            rate_limit_post_per_window: u32::MAX,
            rate_limit_get_per_window: u32::MAX,
            rate_limit_receipt_per_window: u32::MAX,
            reclaim_interval_ms: 500,
            ..RelayLimits::default()
        };
        let handle = RelayServer::start(cfg, Arc::new(SystemClock::new())).await?;
        let url = handle.base_url().to_string();
        let key = handle.active_signing_key();
        let rid = handle.relay_id().to_string();
        embedded_handle = Some(handle);
        temp_data_dir = Some(dir);
        (url, rid, key, "embedded".to_string())
    };

    let workers_count = opts.workers.max(1);
    let mailboxes_count = opts.mailboxes.max(1);

    let mut client_builder = reqwest::Client::builder()
        .pool_max_idle_per_host(workers_count.max(4) * 2)
        .timeout(Duration::from_secs(15));
    if let Some(ca_path) = &opts.ca_cert {
        let pem = std::fs::read(ca_path)?;
        let cert = reqwest::Certificate::from_pem(&pem)?;
        client_builder = client_builder.add_root_certificate(cert);
    }
    let client = client_builder.build()?;

    let now_ms = SystemClock::new().now_ms();
    let token_exp_ms = now_ms + 24 * 60 * 60 * 1_000;
    let mut mb_tokens = Vec::with_capacity(mailboxes_count);

    for idx in 0..mailboxes_count {
        let mb = format!("mbx_bench_{idx:08}");
        let dev = format!("dev_bench_{idx:08}");
        let write_tok = sign_capability_token(
            &CapabilityClaims {
                version: PROTOCOL_VERSION,
                token_id: format!("tok_bw_{idx:08}"),
                key_version: signing_key.key_version,
                relay_id: relay_id.clone(),
                mailbox_handle: mb.clone(),
                device_id: None,
                scope: CapabilityScope::Write {
                    grant: WriteGrantKind::Contact,
                },
                issued_at_ms: now_ms,
                expires_at_ms: token_exp_ms,
                max_payload_bytes: None,
            },
            &signing_key,
        )?;
        let read_tok = sign_capability_token(
            &CapabilityClaims {
                version: PROTOCOL_VERSION,
                token_id: format!("tok_br_{idx:08}"),
                key_version: signing_key.key_version,
                relay_id: relay_id.clone(),
                mailbox_handle: mb.clone(),
                device_id: Some(dev.clone()),
                scope: CapabilityScope::Read,
                issued_at_ms: now_ms,
                expires_at_ms: token_exp_ms,
                max_payload_bytes: None,
            },
            &signing_key,
        )?;
        let ack_tok = sign_capability_token(
            &CapabilityClaims {
                version: PROTOCOL_VERSION,
                token_id: format!("tok_ba_{idx:08}"),
                key_version: signing_key.key_version,
                relay_id: relay_id.clone(),
                mailbox_handle: mb.clone(),
                device_id: Some(dev),
                scope: CapabilityScope::Ack,
                issued_at_ms: now_ms,
                expires_at_ms: token_exp_ms,
                max_payload_bytes: None,
            },
            &signing_key,
        )?;
        mb_tokens.push((mb, write_tok, read_tok, ack_tok));
    }

    let mb_tokens = Arc::new(mb_tokens);
    let payload = Arc::new(vec![0xA5u8; opts.payload_bytes.max(16)]);
    let completed = Arc::new(AtomicU64::new(0));
    let lost = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(AtomicU64::new(0));
    let seq_gen = Arc::new(AtomicU64::new(1));

    let post_lat = Arc::new(Mutex::new(Vec::<f64>::new()));
    let inbox_lat = Arc::new(Mutex::new(Vec::<f64>::new()));
    let receipt_lat = Arc::new(Mutex::new(Vec::<f64>::new()));

    let peak_queued = Arc::new(AtomicU64::new(0));
    let peak_bytes = Arc::new(AtomicU64::new(0));
    let max_lag = Arc::new(AtomicU64::new(0));
    let observed_peak_rss = Arc::new(AtomicU64::new(0));

    let started = Instant::now();
    let duration = Duration::from_secs(opts.duration_secs.max(1));
    let deadline = started + duration;
    let tokio_started = tokio::time::Instant::now();
    let tokio_deadline = tokio_started + duration;

    // 后台周期轮询 `/v1/health` 与本进程 RSS 峰值
    let health_client = client.clone();
    let health_url = format!("{base_url}{PATH_GET_HEALTH}");
    let pq = Arc::clone(&peak_queued);
    let pb = Arc::clone(&peak_bytes);
    let ml = Arc::clone(&max_lag);
    let rss_peak_tracker = Arc::clone(&observed_peak_rss);
    let health_task = tokio::spawn(async move {
        while Instant::now() < deadline {
            if let Ok(resp) = health_client.get(&health_url).send().await {
                if let Ok(h) = resp.json::<HealthResponse>().await {
                    pq.fetch_max(h.queued_envelopes, Ordering::Relaxed);
                    pb.fetch_max(h.queued_bytes, Ordering::Relaxed);
                    ml.fetch_max(h.reclaim_lag_ms, Ordering::Relaxed);
                }
            }
            let (cur, peak) = current_process_memory_kib();
            if let Some(v) = peak.or(cur) {
                rss_peak_tracker.fetch_max(v, Ordering::Relaxed);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::time::sleep(remaining.min(Duration::from_millis(250))).await;
        }
    });

    let mut worker_handles = Vec::with_capacity(workers_count);
    for wid in 0..workers_count {
        let client = client.clone();
        let base_url = base_url.clone();
        let relay_id = relay_id.clone();
        let mb_tokens = Arc::clone(&mb_tokens);
        let payload = Arc::clone(&payload);
        let completed = Arc::clone(&completed);
        let lost = Arc::clone(&lost);
        let errors = Arc::clone(&errors);
        let seq_gen = Arc::clone(&seq_gen);
        let post_lat = Arc::clone(&post_lat);
        let inbox_lat = Arc::clone(&inbox_lat);
        let receipt_lat = Arc::clone(&receipt_lat);

        // 恒定速率模式下将 100 路并发均匀错峰调度，使总发件速率贴合 target_rate_per_sec 且无突刺。
        let pacing = effective_rate.map(|rate| {
            let interval = Duration::from_secs_f64((workers_count as f64) / rate);
            let initial_offset = Duration::from_secs_f64((wid as f64) / rate);
            (initial_offset, interval)
        });

        worker_handles.push(tokio::spawn(async move {
            let mut local_post = Vec::with_capacity(256);
            let mut local_inbox = Vec::with_capacity(256);
            let mut local_receipt = Vec::with_capacity(256);

            let post_url = format!("{base_url}{PATH_POST_ENVELOPES}");
            let inbox_url = format!("{base_url}{PATH_GET_INBOX}?cursor=0&limit=50");
            let receipt_url = format!("{base_url}{PATH_POST_RECEIPTS}");

            let mut next_tick = pacing.map(|(offset, _)| tokio_started + offset);
            let tick_interval = pacing.map(|(_, interval)| interval);

            loop {
                if let Some(target_tick) = next_tick {
                    if target_tick >= tokio_deadline {
                        break;
                    }
                    let now_tk = tokio::time::Instant::now();
                    if target_tick > now_tk {
                        tokio::time::sleep_until(target_tick).await;
                    }
                    if let Some(iv) = tick_interval {
                        next_tick = Some(target_tick + iv);
                    }
                }

                if Instant::now() >= deadline {
                    break;
                }

                let id = seq_gen.fetch_add(1, Ordering::Relaxed);
                let mb_idx = if mb_tokens.len() >= workers_count {
                    wid
                } else {
                    (wid + id as usize) % mb_tokens.len()
                };
                let (mb, wtok, rtok, atok) = &mb_tokens[mb_idx];
                let delivery_id = format!("dlv_bench_{wid:03}_{id:012}");
                let exp = SystemClock::new().now_ms() + MAX_ENVELOPE_TTL_MS;

                let req_body = PostEnvelopeRequest::from_ciphertext(
                    delivery_id.clone(),
                    mb.clone(),
                    exp,
                    &payload,
                );

                // 1) POST /v1/envelopes
                let t0 = Instant::now();
                let post_res = client
                    .post(&post_url)
                    .header(AUTHORIZATION, format!("Bearer {wtok}"))
                    .json(&req_body)
                    .send()
                    .await;
                let post_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let Ok(resp) = post_res else {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                if !resp.status().is_success() {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let Ok(post_parsed) = resp.json::<PostEnvelopeResponse>().await else {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                local_post.push(post_ms);

                // 2) GET /v1/inbox
                let t1 = Instant::now();
                let inbox_res = client
                    .get(&inbox_url)
                    .header(AUTHORIZATION, format!("Bearer {rtok}"))
                    .send()
                    .await;
                let inbox_ms = t1.elapsed().as_secs_f64() * 1000.0;
                let Ok(ir) = inbox_res else {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                if !ir.status().is_success() {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let Ok(inbox_parsed) = ir.json::<GetInboxResponse>().await else {
                    errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                local_inbox.push(inbox_ms);

                let found = inbox_parsed
                    .items
                    .iter()
                    .find(|it| it.delivery_id == delivery_id);
                let ack_token = match (found, post_parsed.ack_token) {
                    (Some(it), _) => it.ack_token.clone(),
                    (None, Some(tok)) => {
                        if !inbox_parsed.has_more {
                            lost.fetch_add(1, Ordering::Relaxed);
                        }
                        tok
                    }
                    (None, None) => {
                        lost.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                };

                // 3) POST /v1/receipts
                let receipt_body = PostReceiptRequest {
                    version: PROTOCOL_VERSION,
                    relay_id: relay_id.clone(),
                    mailbox_handle: mb.clone(),
                    delivery_id,
                    ack_token,
                };
                let t2 = Instant::now();
                let rc_res = client
                    .post(&receipt_url)
                    .header(AUTHORIZATION, format!("Bearer {atok}"))
                    .json(&receipt_body)
                    .send()
                    .await;
                let rc_ms = t2.elapsed().as_secs_f64() * 1000.0;
                match rc_res {
                    Ok(r) if r.status().is_success() => {
                        local_receipt.push(rc_ms);
                        completed.fetch_add(1, Ordering::Relaxed);
                    }
                    _ => {
                        errors.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }

            post_lat.lock().await.extend(local_post);
            inbox_lat.lock().await.extend(local_inbox);
            receipt_lat.lock().await.extend(local_receipt);
        }));
    }

    for h in worker_handles {
        let _ = h.await;
    }
    let _ = health_task.await;

    let elapsed_secs = started.elapsed().as_secs_f64().max(0.001);
    let final_health = client
        .get(format!("{base_url}{PATH_GET_HEALTH}"))
        .send()
        .await?
        .json::<HealthResponse>()
        .await?;

    let final_rejected = final_health.rejected_total;
    max_lag.fetch_max(final_health.reclaim_lag_ms, Ordering::Relaxed);
    peak_queued.fetch_max(final_health.queued_envelopes, Ordering::Relaxed);
    peak_bytes.fetch_max(final_health.queued_bytes, Ordering::Relaxed);

    let (final_rss_kib, os_peak_rss_kib) = current_process_memory_kib();
    let polled_peak = observed_peak_rss.load(Ordering::Relaxed);
    let peak_rss_kib = match (os_peak_rss_kib, polled_peak > 0) {
        (Some(p), true) => Some(p.max(polled_peak)),
        (Some(p), false) => Some(p),
        (None, true) => Some(polled_peak),
        (None, false) => final_rss_kib,
    };
    let peak_rss_mib = peak_rss_kib.map(|k| (k as f64) / 1024.0);
    let within_512mib_rss_target = peak_rss_mib.map(|mib| mib <= 512.0);

    // 显式优雅关闭内嵌实例后再删除临时目录，兼容 Windows SQLite 文件锁。
    if let Some(handle) = embedded_handle {
        drop(client);
        handle.shutdown().await;
    }
    if let Some(dir) = temp_data_dir {
        let _ = std::fs::remove_dir_all(dir);
    }

    let mut p_lat = post_lat.lock().await.clone();
    let mut i_lat = inbox_lat.lock().await.clone();
    let mut r_lat = receipt_lat.lock().await.clone();

    let total_done = completed.load(Ordering::Relaxed);

    Ok(BenchReport {
        mode,
        target_url: base_url,
        host_os: std::env::consts::OS.to_string(),
        host_arch: std::env::consts::ARCH.to_string(),
        duration_secs: elapsed_secs,
        nominal_30min_gate_met: elapsed_secs >= 1800.0,
        workers: workers_count,
        mailboxes: mailboxes_count,
        payload_bytes: opts.payload_bytes.max(16),
        target_rate_per_sec: effective_rate,
        completed_cycles: total_done,
        envelopes_per_sec: (total_done as f64) / elapsed_secs,
        lost_envelopes: lost.load(Ordering::Relaxed),
        errors: errors.load(Ordering::Relaxed),
        post_p50_ms: percentile(&mut p_lat, 50.0),
        post_p95_ms: percentile(&mut p_lat, 95.0),
        post_p99_ms: percentile(&mut p_lat, 99.0),
        inbox_p50_ms: percentile(&mut i_lat, 50.0),
        inbox_p95_ms: percentile(&mut i_lat, 95.0),
        inbox_p99_ms: percentile(&mut i_lat, 99.0),
        receipt_p50_ms: percentile(&mut r_lat, 50.0),
        receipt_p95_ms: percentile(&mut r_lat, 95.0),
        receipt_p99_ms: percentile(&mut r_lat, 99.0),
        peak_queued_envelopes: peak_queued.load(Ordering::Relaxed),
        peak_queued_bytes: peak_bytes.load(Ordering::Relaxed),
        final_rejected_total: final_rejected,
        max_reclaim_lag_ms: max_lag.load(Ordering::Relaxed),
        process_rss_kib: peak_rss_kib,
        peak_rss_kib,
        final_rss_kib,
        peak_rss_mib,
        within_512mib_rss_target,
    })
}

fn percentile(samples: &mut [f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let rank = ((p / 100.0) * (samples.len().saturating_sub(1) as f64)).round() as usize;
    samples[rank.min(samples.len() - 1)]
}

/// 返回 `(current_rss_kib, peak_rss_kib)`。
#[cfg(target_os = "linux")]
pub fn current_process_memory_kib() -> (Option<u64>, Option<u64>) {
    let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
        return (None, None);
    };
    let mut cur = None;
    let mut peak = None;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            cur = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            peak = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        }
    }
    (cur, peak)
}

/// 返回 Windows 进程 `(WorkingSetSize KiB, PeakWorkingSetSize KiB)`。
#[cfg(windows)]
pub fn current_process_memory_kib() -> (Option<u64>, Option<u64>) {
    use std::ffi::c_void;
    use std::mem::{size_of, MaybeUninit};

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
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    let mut counters = MaybeUninit::<ProcessMemoryCounters>::zeroed();
    let cb = size_of::<ProcessMemoryCounters>() as u32;
    let ok = unsafe {
        (*counters.as_mut_ptr()).cb = cb;
        K32GetProcessMemoryInfo(GetCurrentProcess(), counters.as_mut_ptr(), cb)
    };
    if ok != 0 {
        let c = unsafe { counters.assume_init() };
        let current_kib = (c.working_set_size as u64) / 1024;
        let peak_kib = (c.peak_working_set_size as u64) / 1024;
        (Some(current_kib), Some(peak_kib))
    } else {
        (None, None)
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn current_process_memory_kib() -> (Option<u64>, Option<u64>) {
    (None, None)
}
