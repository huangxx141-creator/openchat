//! OpenChat M3 量化性能基线实测套件。
//!
//! 在同一测试宿主机上实测四项核心量化指标并输出结构化 JSON：
//! 1. 预置 10,000 条本地 SQLCipher 加密文字消息冷启到会话可读 p50/p95/p99；
//! 2. 100 次 1 KiB 单聊发送本地落库 p95 与对端设备持久化 p95（双 HTTPS 驿站 N1/N2）；
//! 3. 3 人与 20 人真实 OpenMLS 群聊扇出副本数、发侧落库 p95、最后在线成员设备持久化 p95 与失败数；
//! 4. 独立 `weiyi-relay` 并发收发闭环压测（吞吐、p50/p95/p99、队列峰值、拒收、丢失、回收滞后与 Windows RSS；
//!    报告中严格如实标注实际压测时长与 30 分钟标称门槛的差异）。

use std::time::Instant;

use rusqlite::params;
use serde::Serialize;
use tempfile::tempdir;
use weiyi_core::{
    KeystoreSecurityLevel, ManualClock, SqlCipherKey, StaticMasterKeyProvider, WeiYiClient,
};
use weiyi_e2e::{BASE_TIME_MS, DualRelayEnv, UserFixture, current_process_rss_kib, percentile_ms};
use weiyi_protocol::MessageDeliveryState;
use weiyi_relay::{BenchOptions, run_benchmark};

#[derive(Debug, Serialize)]
struct ColdStartBenchResult {
    prepopulated_messages: usize,
    conversations: usize,
    samples: usize,
    failures: usize,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
}

#[derive(Debug, Serialize)]
struct Direct1KiBBenchResult {
    samples: usize,
    payload_bytes: usize,
    failures: usize,
    local_persist_p50_ms: f64,
    local_persist_p95_ms: f64,
    local_persist_p99_ms: f64,
    peer_persist_p50_ms: f64,
    peer_persist_p95_ms: f64,
    peer_persist_p99_ms: f64,
}

#[derive(Debug, Serialize)]
struct GroupFanoutBenchResult {
    member_count: usize,
    recipient_devices: usize,
    relays_per_recipient: usize,
    replicas_per_message: usize,
    samples: usize,
    failures: usize,
    sender_persist_p95_ms: f64,
    last_online_device_persist_p50_ms: f64,
    last_online_device_persist_p95_ms: f64,
    last_online_device_persist_p99_ms: f64,
}

#[derive(Debug, Serialize)]
struct FullPerfReport {
    cold_start_10k: ColdStartBenchResult,
    direct_100x_1kib: Direct1KiBBenchResult,
    group_3_members: GroupFanoutBenchResult,
    group_20_members: GroupFanoutBenchResult,
    relay_stress: weiyi_relay::BenchReport,
    host_process_rss_kib: Option<u64>,
}

fn accept_group_member(
    group_id: &str,
    owner: &mut UserFixture,
    invitee: &mut UserFixture,
    existing: &mut [UserFixture],
) {
    owner.client_mut().sync_now().unwrap();
    invitee.client_mut().sync_now().unwrap();
    let inv = invitee
        .client()
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming" && i.group_id.as_deref() == Some(group_id))
        .expect("受邀成员未收到入群邀请");
    invitee
        .client_mut()
        .accept_group_invite(group_id, &inv.invite_id)
        .unwrap();
    invitee.client_mut().sync_now().unwrap();
    owner.client_mut().sync_now().unwrap();
    invitee.client_mut().sync_now().unwrap();
    for m in existing.iter_mut() {
        m.client_mut().sync_now().unwrap();
    }
    owner.client_mut().sync_now().unwrap();
}

fn run_group_fanout_bench(member_count: usize, samples: usize) -> GroupFanoutBenchResult {
    let env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let tag = format!("perf_g{member_count}");

    let mut owner = env.create_user("Owner", transport.clone(), &tag);
    let mut members: Vec<UserFixture> = Vec::with_capacity(member_count - 1);
    for i in 1..member_count {
        let mut m = env.create_user(&format!("M{i:02}"), transport.clone(), &tag);
        let _ = env.make_verified_friends(&mut owner, &mut m);
        members.push(m);
    }

    let all_ids: Vec<String> = members.iter().map(|m| m.identity_id.clone()).collect();
    let grp = owner
        .client_mut()
        .create_group(&format!("压测群{member_count}人"), &all_ids)
        .expect("创建压测群失败");
    let group_id = grp.group_id.clone();
    let conv_id = grp.conversation_id.clone();
    owner.client_mut().sync_now().unwrap();

    // 全部成员依次接受入群并完成真实 OpenMLS 树收敛
    for idx in 0..members.len() {
        let (left, rest) = members.split_at_mut(idx);
        let (cur, _right) = rest.split_first_mut().unwrap();
        accept_group_member(&group_id, &mut owner, cur, left);
    }
    assert_eq!(
        owner
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .active_member_count,
        member_count
    );

    let mut sender_ms = Vec::with_capacity(samples);
    let mut last_dev_ms = Vec::with_capacity(samples);
    let mut failures = 0usize;
    let payload_body = format!("G{member_count}_PERF_{}", "微".repeat(120));

    for i in 0..samples {
        let body = format!("{payload_body}_{i:03}");
        let t0 = Instant::now();
        let sent = match owner.client_mut().send_text_message(&conv_id, &body, true) {
            Ok(m) => m,
            Err(_) => {
                failures += 1;
                continue;
            }
        };
        let t_local = t0.elapsed().as_secs_f64() * 1000.0;
        sender_ms.push(t_local);

        if owner.client_mut().sync_now().is_err() {
            failures += 1;
            continue;
        }
        let mut all_ok = true;
        for m in members.iter_mut() {
            if m.client_mut().sync_now().is_err() {
                all_ok = false;
            }
        }
        let t_last = t0.elapsed().as_secs_f64() * 1000.0;

        // 验证最后在线设备已真正解密持久化该消息（使用该成员自己的本地群会话 ID）
        let last_member = members.last().unwrap();
        let last_member_conv = last_member.group_conv_id(&group_id);
        let last_has = last_member
            .client()
            .get_messages(&last_member_conv, None, 10)
            .map(|p| p.items.iter().any(|it| it.message_id == sent.message_id))
            .unwrap_or(false);
        if all_ok && last_has {
            last_dev_ms.push(t_last);
        } else {
            failures += 1;
        }
        // 让群主收齐本轮回执，保持队列整洁
        let _ = owner.client_mut().sync_now();
    }

    let recipient_devices = member_count - 1;
    let relays_per_recipient = 2;
    let replicas_per_message = recipient_devices * relays_per_recipient;

    // 抽检最后一条消息的冻结分母与双驿站副本数完全一致
    let last_msg = owner
        .client()
        .get_messages(&conv_id, None, 5)
        .unwrap()
        .items
        .into_iter()
        .rev()
        .find(|m| !m.is_system)
        .unwrap();
    let detail = owner
        .client()
        .get_message_delivery_detail(&last_msg.message_id)
        .unwrap();
    assert_eq!(detail.recipients.len(), recipient_devices);
    assert_eq!(detail.relay_replicas.len(), replicas_per_message);

    for mut m in members {
        m.close_client();
    }
    owner.close_client();
    env.shutdown();

    GroupFanoutBenchResult {
        member_count,
        recipient_devices,
        relays_per_recipient,
        replicas_per_message,
        samples,
        failures,
        sender_persist_p95_ms: percentile_ms(&sender_ms, 0.95),
        last_online_device_persist_p50_ms: percentile_ms(&last_dev_ms, 0.50),
        last_online_device_persist_p95_ms: percentile_ms(&last_dev_ms, 0.95),
        last_online_device_persist_p99_ms: percentile_ms(&last_dev_ms, 0.99),
    }
}

#[test]
fn m3_quantitative_performance_suite() {
    weiyi_relay::ensure_crypto_provider();

    // =====================================================================
    // 1. 预置 10,000 条本地加密文字消息冷启到会话可读 p95（20 次冷启采样）
    // =====================================================================
    let cold_dir = tempdir().unwrap();
    let cold_db_path = cold_dir.path().join("cold_10k.db");
    let cold_key = SqlCipherKey::generate();
    let cold_provider =
        StaticMasterKeyProvider::new(cold_key.clone(), KeystoreSecurityLevel::StrongBox);
    let cold_clock = std::sync::Arc::new(ManualClock::new(BASE_TIME_MS));
    let dummy_env = DualRelayEnv::start_default();
    let dummy_transport = dummy_env.build_http_transport();

    // 先通过 WeiYiClient 初始化真实 SQLCipher Schema 与身份
    {
        let mut c = WeiYiClient::open_with_deps(
            &cold_db_path,
            &cold_provider,
            cold_clock.clone(),
            dummy_transport.clone(),
            false,
        )
        .unwrap();
        let _ = c.create_identity("ColdUser").unwrap();
        c.close().unwrap();
    }

    // 用同一 SQLCipher 密钥批量预置 20 个会话、共 10,000 条真实加密消息（首会话含 5,250 条，其余 19 个各 250 条）
    let hot_conv_id = "conv_cold_hot_00".to_string();
    {
        let mut conn = rusqlite::Connection::open(&cold_db_path).unwrap();
        let hex_key = cold_key.to_hex();
        conn.pragma_update(None, "key", format!("x'{hex_key}'"))
            .unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")
            .unwrap();
        let tx = conn.transaction().unwrap();
        for c_idx in 0..20usize {
            let cid = if c_idx == 0 {
                hot_conv_id.clone()
            } else {
                format!("conv_cold_{c_idx:02}")
            };
            let cnt = if c_idx == 0 { 5250usize } else { 250usize };
            tx.execute(
                "INSERT INTO conversations (
                    conversation_id, kind, title, peer_identity_id, group_id,
                    mls_group_id_b64, current_epoch, unread_count,
                    last_message_preview, last_sender_name, last_activity_ms, created_at_ms
                 ) VALUES (?1, 'direct', ?2, ?3, NULL, ?4, 1, 0, '最新消息预览', '对端', ?5, ?5)",
                params![
                    &cid,
                    format!("联系人_{c_idx:02}"),
                    format!("id_peer_{c_idx:02}"),
                    format!("Z2lkX3swfQ==_{c_idx}"),
                    (BASE_TIME_MS + (c_idx as u64) * 1000) as i64,
                ],
            )
            .unwrap();
            let mut ins = tx
                .prepare_cached(
                    "INSERT INTO messages (
                        message_id, conversation_id, conversation_kind, sender_identity_id,
                        sender_device_id, sender_display_name, is_outgoing, is_system,
                        epoch, body, delivery_state, expires_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 'direct', 'id_peer', 'dev_peer', '对端', 0, 0, 1, ?3, 'device_delivered', ?4, ?5, ?5)",
                )
                .unwrap();
            for m_idx in 0..cnt {
                let ts = BASE_TIME_MS + ((c_idx * 1000 + m_idx) as u64) * 10;
                ins.execute(params![
                    format!("msg_{c_idx:02}_{m_idx:05}"),
                    &cid,
                    format!("OpenChat 历史消息 #{c_idx:02}-{m_idx:05}：端到端加密本地持久记录"),
                    (ts + 604_800_000) as i64,
                    ts as i64,
                ])
                .unwrap();
            }
        }
        tx.commit().unwrap();
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }

    let cold_samples_n = 20usize;
    let mut cold_latencies = Vec::with_capacity(cold_samples_n);
    let mut cold_failures = 0usize;
    for _ in 0..cold_samples_n {
        let t0 = Instant::now();
        let res = WeiYiClient::open_with_deps(
            &cold_db_path,
            &cold_provider,
            cold_clock.clone(),
            dummy_transport.clone(),
            false,
        )
        .and_then(|c| {
            let convs = c.list_conversations(50, 0)?;
            let page = c.get_messages(&hot_conv_id, None, 40)?;
            assert_eq!(convs.len(), 20);
            assert_eq!(page.items.len(), 40);
            assert!(page.has_more);
            let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
            c.close()?;
            Ok(elapsed)
        });
        match res {
            Ok(ms) => cold_latencies.push(ms),
            Err(_) => cold_failures += 1,
        }
    }
    let cold_result = ColdStartBenchResult {
        prepopulated_messages: 10_000,
        conversations: 20,
        samples: cold_samples_n,
        failures: cold_failures,
        p50_ms: percentile_ms(&cold_latencies, 0.50),
        p95_ms: percentile_ms(&cold_latencies, 0.95),
        p99_ms: percentile_ms(&cold_latencies, 0.99),
        max_ms: cold_latencies.iter().copied().fold(0.0, f64::max),
    };
    assert_eq!(cold_result.failures, 0);

    // =====================================================================
    // 2. 100 次 1 KiB 单聊发送本地落库 p95 与对端持久化 p95
    // =====================================================================
    let mut alice = dummy_env.create_user("PerfAlice", dummy_transport.clone(), "perf_dm");
    let mut bob = dummy_env.create_user("PerfBob", dummy_transport.clone(), "perf_dm");
    let dm_conv = dummy_env.make_verified_friends(&mut alice, &mut bob);

    let dm_samples_n = 100usize;
    let mut local_ms = Vec::with_capacity(dm_samples_n);
    let mut peer_ms = Vec::with_capacity(dm_samples_n);
    let mut dm_failures = 0usize;

    for i in 0..dm_samples_n {
        let prefix = format!("DM1K_{i:03}_");
        let pad_len = 1024 - prefix.len();
        let body = format!("{prefix}{}", "A".repeat(pad_len));
        assert_eq!(body.len(), 1024);

        let t0 = Instant::now();
        let sent = match alice.client_mut().send_text_message(&dm_conv, &body, false) {
            Ok(m) => m,
            Err(_) => {
                dm_failures += 1;
                continue;
            }
        };
        let t_local = t0.elapsed().as_secs_f64() * 1000.0;
        local_ms.push(t_local);

        let sync_ok = alice.client_mut().sync_now().is_ok() && bob.client_mut().sync_now().is_ok();
        let t_peer = t0.elapsed().as_secs_f64() * 1000.0;

        let bob_has = bob
            .client()
            .get_messages(&dm_conv, None, 5)
            .map(|p| p.items.iter().any(|m| m.message_id == sent.message_id))
            .unwrap_or(false);
        if sync_ok && bob_has {
            peer_ms.push(t_peer);
        } else {
            dm_failures += 1;
        }
        // 让 A 消费回执确认送达
        let _ = alice.client_mut().sync_now();
    }
    let last_dm_id = alice
        .client()
        .get_messages(&dm_conv, None, 5)
        .unwrap()
        .items
        .into_iter()
        .rev()
        .find(|m| !m.is_system)
        .unwrap()
        .message_id;
    assert_eq!(
        alice
            .client()
            .get_message_view(&last_dm_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    let dm_result = Direct1KiBBenchResult {
        samples: dm_samples_n,
        payload_bytes: 1024,
        failures: dm_failures,
        local_persist_p50_ms: percentile_ms(&local_ms, 0.50),
        local_persist_p95_ms: percentile_ms(&local_ms, 0.95),
        local_persist_p99_ms: percentile_ms(&local_ms, 0.99),
        peer_persist_p50_ms: percentile_ms(&peer_ms, 0.50),
        peer_persist_p95_ms: percentile_ms(&peer_ms, 0.95),
        peer_persist_p99_ms: percentile_ms(&peer_ms, 0.99),
    };
    assert_eq!(dm_result.failures, 0);

    alice.close_client();
    bob.close_client();
    dummy_env.shutdown();

    // =====================================================================
    // 3. 3 人与 20 人真实 OpenMLS 群聊扇出与最后在线设备持久化 p95
    // =====================================================================
    let group_3 = run_group_fanout_bench(3, 10);
    assert_eq!(group_3.failures, 0);
    assert_eq!(group_3.replicas_per_message, 4);

    let group_20 = run_group_fanout_bench(20, 10);
    assert_eq!(group_20.failures, 0);
    assert_eq!(group_20.replicas_per_message, 38);

    // =====================================================================
    // 4. 独立 weiyi-relay 并发收发闭环压测（缩短版 30s，诚实记录与 30 分钟门槛差异）
    // =====================================================================
    let stress_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let relay_stress = stress_rt
        .block_on(run_benchmark(BenchOptions {
            url: None,
            relay_id: "relay-perf-stress-01".into(),
            signing_key_hex: None,
            key_version: 1,
            ca_cert: None,
            duration_secs: 30,
            workers: 16,
            mailboxes: 64,
            payload_bytes: 1024,
        }))
        .expect("驿站并发闭环压测失败");
    assert_eq!(
        relay_stress.lost_envelopes, 0,
        "驿站压测绝不允许丢失已接纳信封"
    );
    assert_eq!(relay_stress.errors, 0, "驿站压测闭环错误数应为 0");
    assert!(relay_stress.completed_cycles > 100);
    assert!(
        !relay_stress.nominal_30min_gate_met,
        "30 秒缩短压测必须如实标记未达 30 分钟标称门槛"
    );

    let full = FullPerfReport {
        cold_start_10k: cold_result,
        direct_100x_1kib: dm_result,
        group_3_members: group_3,
        group_20_members: group_20,
        relay_stress,
        host_process_rss_kib: current_process_rss_kib(),
    };
    println!(
        "WEIYI_PERF_REPORT_JSON:{}",
        serde_json::to_string_pretty(&full).unwrap()
    );
}
