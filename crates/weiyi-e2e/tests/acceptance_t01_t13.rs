//! OpenChat M3 端到端联合验收测试矩阵（T01–T13）。
//!
//! 全部用例严格遵循独立边界：
//! - 每位用户拥有独立 SQLCipher 加密数据库文件、独立 32 字节密钥、独立 Ed25519 身份与 OpenMLS 状态；
//! - 两个真实运行的 `weiyi-relay::RelayServer` HTTPS 节点（N1、N2），各自独立数据目录与签名密钥；
//! - T02 使用真实独立操作系统子进程（`weiyi-crash-worker`）触发三类崩溃点硬退出并跨进程重启恢复；
//! - T07 采集真实 `weiyi-relay` 结构化日志、双节点 SQLite 文件、未解锁客户端 SQLCipher 文件与通知载荷，验证零明文命中。

use std::io::Write;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tracing_subscriber::fmt::MakeWriter;
use weiyi_core::{CoreError, CoreEvent, Failpoint, LocalRelayConfig, SyncReport};
use weiyi_e2e::{ControlledRelayTransport, DualRelayEnv, UserFixture, scan_db_bundle_for_canary};
use weiyi_protocol::{
    CapabilityScope, ContactTrustState, EnvelopeAcceptStatus, ErrorCode, GetInboxResponse,
    MAX_ENVELOPE_TTL_MS, MAX_GROUP_MEMBERS, MemberState, MessageDeliveryState, PATH_GET_INBOX,
    PATH_POST_ENVELOPES, PATH_POST_RECEIPTS, PROTOCOL_VERSION, PostEnvelopeRequest,
    PostEnvelopeResponse, PostReceiptRequest, RevocationEntry, RevocationReason, SignedGroupInvite,
    WriteGrantKind,
};
use weiyi_relay::{Clock, RelayLimits};

// =========================================================================
// T07 全局日志捕获器（捕获真实 weiyi-relay 结构化 JSON 日志）
// =========================================================================

static LOG_BUFFER: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();

#[derive(Clone)]
struct SharedLogWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        guard.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for SharedLogWriter {
    type Writer = SharedLogWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn ensure_log_capture_initialized() -> Arc<Mutex<Vec<u8>>> {
    let buf = LOG_BUFFER
        .get_or_init(|| {
            let shared = Arc::new(Mutex::new(Vec::<u8>::new()));
            let writer = SharedLogWriter(Arc::clone(&shared));
            let _ = tracing_subscriber::fmt()
                .json()
                .with_max_level(tracing::Level::DEBUG)
                .with_writer(writer)
                .try_init();
            shared
        })
        .clone();
    buf
}

/// 辅助：让群成员受邀者接受全部待处理入群邀请并完成群主顺序提交与全员同步。
fn accept_pending_group_invite_and_converge(
    group_id: &str,
    owner: &mut UserFixture,
    invitee: &mut UserFixture,
    existing_members: &mut [&mut UserFixture],
) {
    owner.client_mut().sync_now().unwrap();
    invitee.client_mut().sync_now().unwrap();
    let inv = invitee
        .client()
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming" && i.group_id.as_deref() == Some(group_id))
        .expect("受邀者未收到群邀请");
    invitee
        .client_mut()
        .accept_group_invite(group_id, &inv.invite_id)
        .expect("受邀者同意入群失败");
    invitee.client_mut().sync_now().unwrap();
    owner.client_mut().sync_now().unwrap();
    invitee.client_mut().sync_now().unwrap();
    for m in existing_members.iter_mut() {
        m.client_mut().sync_now().unwrap();
    }
    owner.client_mut().sync_now().unwrap();
}

// =========================================================================
// T01｜离线重启：A 离线发 10 条并强退重启 -> 联网后 B 收正好 10 条，两端重启无重复
// =========================================================================

#[test]
fn t01_offline_restart_10_messages_exact_delivery() {
    let env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let mut alice = env.create_user("Alice", transport.clone(), "t01_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t01_grp");

    let conv_id = env.make_verified_friends(&mut alice, &mut bob);
    let _ = bob.client_mut().poll_events(256);

    // 1. A 进入飞行/离线模式发 10 条消息
    alice.client_mut().set_offline_mode(true);
    let mut sent_ids = Vec::new();
    for i in 1..=10 {
        let msg = alice
            .client_mut()
            .send_text_message(&conv_id, &format!("T01_OFFLINE_MSG_{i:02}"), false)
            .expect("离线入队发送失败");
        assert_eq!(msg.delivery_state, MessageDeliveryState::Pending);
        assert_eq!(msg.delivery_label, "待发送");
        sent_ids.push(msg.message_id);
    }

    // 2. 模拟 A 离线强退重启（不联网同步直接关库重开）
    alice.reopen_client(env.core_clock(), transport.clone());
    let after_restart_a = alice.client().get_messages(&conv_id, None, 50).unwrap();
    let user_msgs_a: Vec<_> = after_restart_a
        .items
        .iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(
        user_msgs_a.len(),
        10,
        "A 重启后本机仍必须保留 10 条待发送消息"
    );
    assert!(
        user_msgs_a
            .iter()
            .all(|m| m.delivery_state == MessageDeliveryState::Pending),
        "A 重启前未联网，10 条消息仍应为待发送"
    );

    // 3. A 联网恢复并同步，B 接收 10 条并回传端到端已保存回执
    alice.client_mut().set_offline_mode(false);
    let rep_a = alice.client_mut().sync_now().unwrap();
    assert!(
        rep_a.outbox_accepted >= 20,
        "双驿站 N1+N2 应共接纳 20 个副本"
    );

    let rep_b = bob.client_mut().sync_now().unwrap();
    assert_eq!(rep_b.inbox_committed, 10, "B 应首次原子落库正好 10 条消息");
    assert_eq!(rep_b.inbox_deduplicated, 10, "双驿站另一副本应全部命中去重");

    let bob_events = bob.client_mut().poll_events(256);
    let recv_events: Vec<_> = bob_events
        .iter()
        .filter(|e| matches!(e, CoreEvent::MessageReceived { .. }))
        .collect();
    assert_eq!(
        recv_events.len(),
        10,
        "B 应只触发 10 次脱敏通知事件，绝无重复"
    );
    for ev in recv_events {
        if let CoreEvent::MessageReceived {
            notification_body, ..
        } = ev
        {
            assert_eq!(notification_body, "收到新消息");
        }
    }

    alice.client_mut().sync_now().unwrap();

    // 4. 校验 B 收到正好 10 条、未读 10、A 全部升至 DeviceDelivered
    let bob_page = bob.client().get_messages(&conv_id, None, 50).unwrap();
    let bob_user_msgs: Vec<_> = bob_page.items.iter().filter(|m| !m.is_system).collect();
    assert_eq!(bob_user_msgs.len(), 10);
    for (idx, m) in bob_user_msgs.iter().enumerate() {
        assert_eq!(m.body, format!("T01_OFFLINE_MSG_{:02}", idx + 1));
    }
    let bob_conv = bob
        .client()
        .list_conversations(50, 0)
        .unwrap()
        .into_iter()
        .find(|c| c.conversation_id == conv_id)
        .unwrap();
    assert_eq!(bob_conv.unread_count, 10);

    for mid in &sent_ids {
        let mv = alice.client().get_message_view(mid).unwrap().unwrap();
        assert_eq!(mv.delivery_state, MessageDeliveryState::DeviceDelivered);
        assert_eq!(mv.delivery_label, "对方设备已收到");
    }

    // 5. 两端均重启并再次同步：数量不变、零重复未读、零重复通知
    alice.reopen_client(env.core_clock(), transport.clone());
    bob.reopen_client(env.core_clock(), transport.clone());
    alice.client_mut().sync_now().unwrap();
    let rep_b2 = bob.client_mut().sync_now().unwrap();
    assert_eq!(rep_b2.inbox_committed, 0);

    let bob_page_after = bob.client().get_messages(&conv_id, None, 50).unwrap();
    assert_eq!(
        bob_page_after.items.iter().filter(|m| !m.is_system).count(),
        10
    );
    let alice_page_after = alice.client().get_messages(&conv_id, None, 50).unwrap();
    assert_eq!(
        alice_page_after
            .items
            .iter()
            .filter(|m| !m.is_system)
            .count(),
        10
    );
    let bob_conv_after = bob
        .client()
        .list_conversations(50, 0)
        .unwrap()
        .into_iter()
        .find(|c| c.conversation_id == conv_id)
        .unwrap();
    assert_eq!(bob_conv_after.unread_count, 10, "重启后未读数不得重复增加");
    assert!(
        bob.client_mut().poll_events(64).is_empty(),
        "重启后不得再产生重复通知"
    );

    alice.close_client();
    bob.close_client();
    env.shutdown();
}

// =========================================================================
// T02｜两个崩溃点（+发侧加密后发送前共三点真实独立子进程硬退出恢复验证）
// =========================================================================

#[test]
fn t02_three_crash_points_real_subprocess_recovery() {
    let worker_bin = env!("CARGO_BIN_EXE_weiyi-crash-worker");
    let env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let raw_http = env.build_raw_http_client();

    let mut alice = env.create_user("Alice", transport.clone(), "t02_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t02_grp");
    let conv_id = env.make_verified_friends(&mut alice, &mut bob);

    let bob_read_n1 = bob
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap()
        .read_token;
    let now_s = env.clock.now_ms().to_string();

    // --- T02-a: B 提交前硬退出（独立子进程退出码 42）---
    let m1 = alice
        .client_mut()
        .send_text_message(&conv_id, "T02_A_BEFORE_COMMIT", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    bob.close_client();
    let out_a = Command::new(worker_bin)
        .args([
            "--db",
            bob.db_path.to_str().unwrap(),
            "--key-hex",
            &bob.key.to_hex(),
            "--now-ms",
            &now_s,
            "--ca-pem",
            env.ca_pem_path.to_str().unwrap(),
            "--mode",
            "before_commit",
        ])
        .output()
        .expect("启动 T02-a 崩溃子进程失败");
    assert_eq!(
        out_a.status.code(),
        Some(42),
        "T02-a 子进程应在 COMMIT 前以退出码 42 终止，stderr={}",
        String::from_utf8_lossy(&out_a.stderr)
    );

    // 校验节点 N1 上信封尚未被清理（提交前绝不清副本）
    let inbox_n1: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_read_n1)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        inbox_n1.items.len(),
        1,
        "B 提交前崩溃时，驿站 N1 绝不得清理副本"
    );

    // 校验 B 本地未写入消息（SQLCipher 未提交事务已完整回滚）
    bob.reopen_client(env.core_clock(), transport.clone());
    assert_eq!(
        bob.client()
            .get_messages(&conv_id, None, 50)
            .unwrap()
            .items
            .iter()
            .filter(|m| !m.is_system)
            .count(),
        0
    );
    bob.close_client();

    // 启动全新 B 子进程执行正常恢复同步
    let out_a_rec = Command::new(worker_bin)
        .args([
            "--db",
            bob.db_path.to_str().unwrap(),
            "--key-hex",
            &bob.key.to_hex(),
            "--now-ms",
            &now_s,
            "--ca-pem",
            env.ca_pem_path.to_str().unwrap(),
            "--mode",
            "sync_normal",
        ])
        .output()
        .expect("启动 T02-a 恢复子进程失败");
    assert!(out_a_rec.status.success());
    let rep_a_rec: SyncReport = serde_json::from_slice(&out_a_rec.stdout).unwrap();
    assert_eq!(rep_a_rec.inbox_committed, 1);
    assert!(rep_a_rec.acks_sent >= 2);

    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m1.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // --- T02-b: B 提交后 ACK 前硬退出（独立子进程退出码 43）---
    let m2 = alice
        .client_mut()
        .send_text_message(&conv_id, "T02_B_AFTER_COMMIT_BEFORE_ACK", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    let out_b = Command::new(worker_bin)
        .args([
            "--db",
            bob.db_path.to_str().unwrap(),
            "--key-hex",
            &bob.key.to_hex(),
            "--now-ms",
            &now_s,
            "--ca-pem",
            env.ca_pem_path.to_str().unwrap(),
            "--mode",
            "after_commit_before_ack",
        ])
        .output()
        .expect("启动 T02-b 崩溃子进程失败");
    assert_eq!(
        out_b.status.code(),
        Some(43),
        "T02-b 子进程应在 COMMIT 后 ACK 前以退出码 43 终止，stderr={}",
        String::from_utf8_lossy(&out_b.stderr)
    );

    // 校验节点 N1 上副本确实仍在（因为 B 在发 ACK 前骤停）
    let inbox_n1_b: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_read_n1)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        inbox_n1_b.items.len(),
        1,
        "B 在 ACK 前骤停，N1 副本尚未清理"
    );

    // 启动全新 B 子进程恢复：应命中 inbox_dedup 不重复落消息、不重复推进 MLS，并补发 ACK + E2E 回执
    let out_b_rec = Command::new(worker_bin)
        .args([
            "--db",
            bob.db_path.to_str().unwrap(),
            "--key-hex",
            &bob.key.to_hex(),
            "--now-ms",
            &now_s,
            "--ca-pem",
            env.ca_pem_path.to_str().unwrap(),
            "--mode",
            "sync_normal",
        ])
        .output()
        .expect("启动 T02-b 恢复子进程失败");
    assert!(out_b_rec.status.success());
    let rep_b_rec: SyncReport = serde_json::from_slice(&out_b_rec.stdout).unwrap();
    assert_eq!(
        rep_b_rec.inbox_committed, 0,
        "重启补拉不得二次落库或重复推进 MLS"
    );
    assert!(
        rep_b_rec.inbox_deduplicated >= 1,
        "重启补拉必须命中 inbox_dedup"
    );
    assert!(rep_b_rec.acks_sent >= 2, "重启必须补发 N1 与 N2 清理 ACK");

    // 确认 N1 已清理干净且 B 总消息正好 2 条、未读正好 2
    let inbox_n1_after: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_read_n1)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        inbox_n1_after.items.is_empty(),
        "补发 ACK 后 N1 副本应已清理"
    );

    bob.reopen_client(env.core_clock(), transport.clone());
    let bob_msgs: Vec<_> = bob
        .client()
        .get_messages(&conv_id, None, 50)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(bob_msgs.len(), 2);
    assert_eq!(bob_msgs[0].body, "T02_A_BEFORE_COMMIT");
    assert_eq!(bob_msgs[1].body, "T02_B_AFTER_COMMIT_BEFORE_ACK");
    let bob_conv = bob
        .client()
        .list_conversations(50, 0)
        .unwrap()
        .into_iter()
        .find(|c| c.conversation_id == conv_id)
        .unwrap();
    assert_eq!(
        bob_conv.unread_count, 2,
        "去重补发 ACK 后未读数必须严格为 2"
    );

    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m2.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // --- T02-c: A 加密持久化后发送前硬退出（独立子进程退出码 44）---
    alice.close_client();
    let out_c = Command::new(worker_bin)
        .args([
            "--db",
            alice.db_path.to_str().unwrap(),
            "--key-hex",
            &alice.key.to_hex(),
            "--now-ms",
            &now_s,
            "--ca-pem",
            env.ca_pem_path.to_str().unwrap(),
            "--mode",
            "after_encrypt_before_send",
            "--conv-id",
            &conv_id,
            "--body",
            "T02_C_AFTER_ENCRYPT_BEFORE_SEND",
        ])
        .output()
        .expect("启动 T02-c 发侧崩溃子进程失败");
    assert_eq!(
        out_c.status.code(),
        Some(44),
        "T02-c 子进程应在加密提交后发送前以退出码 44 终止，stderr={}",
        String::from_utf8_lossy(&out_c.stderr)
    );

    // 启动全新 A 子进程恢复：直接重投 Outbox 中既有密文而不重加密或二次推进 MLS 状态
    let out_c_rec = Command::new(worker_bin)
        .args([
            "--db",
            alice.db_path.to_str().unwrap(),
            "--key-hex",
            &alice.key.to_hex(),
            "--now-ms",
            &now_s,
            "--ca-pem",
            env.ca_pem_path.to_str().unwrap(),
            "--mode",
            "sync_normal",
        ])
        .output()
        .expect("启动 T02-c 恢复子进程失败");
    assert!(out_c_rec.status.success());
    let rep_c_rec: SyncReport = serde_json::from_slice(&out_c_rec.stdout).unwrap();
    assert!(
        rep_c_rec.outbox_accepted >= 2,
        "重启必须直接重投既有双站密文"
    );

    // B 正常解密该消息，且 A 后续再发新消息 B 仍可无缝解密（证明 MLS 棘轮未分叉）
    bob.client_mut().sync_now().unwrap();
    alice.reopen_client(env.core_clock(), transport.clone());
    alice.client_mut().sync_now().unwrap();

    let m4 = alice
        .client_mut()
        .send_text_message(&conv_id, "T02_D_POST_CRASH_CONTINUOUS", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();

    let bob_final: Vec<_> = bob
        .client()
        .get_messages(&conv_id, None, 50)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(bob_final.len(), 4);
    assert_eq!(bob_final[2].body, "T02_C_AFTER_ENCRYPT_BEFORE_SEND");
    assert_eq!(bob_final[3].body, "T02_D_POST_CRASH_CONTINUOUS");
    assert_eq!(
        alice
            .client()
            .get_message_view(&m4.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    alice.close_client();
    bob.close_client();
    env.shutdown();
}

// =========================================================================
// T03｜多副本、防复活墓碑与错误授权拒收
// =========================================================================

#[test]
fn t03_multi_replica_tombstone_and_wrong_auth_rejected() {
    let mut env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let raw_http = env.build_raw_http_client();

    let mut alice = env.create_user("Alice", transport.clone(), "t03_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t03_grp");
    let mut charlie = env.create_user("Charlie", transport.clone(), "t03_grp");
    let conv_id = env.make_verified_friends(&mut alice, &mut bob);

    // 1. N2 离线、N1 在线：A 发送 -> 只能标“已寄存”（绝非“对方设备已收到”）并呈单站降级
    env.stop_n2();
    let m1 = alice
        .client_mut()
        .send_text_message(&conv_id, "T03_N1_ONLY_ACCEPTED", false)
        .unwrap();
    let rep1 = alice.client_mut().sync_now().unwrap();
    assert!(rep1.degraded_single_relay, "仅 N1 接纳时应标记单站降级");
    let mv1 = alice
        .client()
        .get_message_view(&m1.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(mv1.delivery_state, MessageDeliveryState::RelayAccepted);
    assert_eq!(mv1.delivery_label, "已寄存");

    // 2. 重启 N2，A 补投 N2 形成 N1/N2 双副本；B 同步只落一条
    let mut limits = RelayLimits::default();
    limits.rate_limit_post_per_window = 50_000;
    limits.rate_limit_get_per_window = 50_000;
    limits.rate_limit_receipt_per_window = 50_000;
    env.restart_n2(limits.clone());

    alice.client_mut().sync_now().unwrap();
    let rep_b = bob.client_mut().sync_now().unwrap();
    assert_eq!(rep_b.inbox_committed, 1, "双站重复副本只能首次落库 1 条");
    assert_eq!(rep_b.inbox_deduplicated, 1, "第二站副本必须命中去重");
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m1.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 3. 签收后重传同 delivery_id 副本绝不复活（防复活墓碑验证）
    let bob_n1_cfg = bob
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap();
    let bob_n2_cfg = bob
        .client()
        .get_local_relay_config("relay-n2-selfhost")
        .unwrap()
        .unwrap();
    let charlie_n1_cfg = charlie
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap();

    // 投递一条探测信封到 N1/N2 以获取真实 delivery_id 与 N1 ack_token
    let probe_dlv = format!(
        "dlv_t03_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    );
    let probe_req = PostEnvelopeRequest::from_ciphertext(
        &probe_dlv,
        &bob.mailbox,
        env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
        b"opaque-ciphertext-t03",
    );
    let r_n1: PostEnvelopeResponse = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
        .bearer_auth(&bob_n1_cfg.contact_write_token)
        .json(&probe_req)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(r_n1.status, EnvelopeAcceptStatus::Accepted);

    let r_n2: PostEnvelopeResponse = raw_http
        .post(format!("{}{}", env.n2_url, PATH_POST_ENVELOPES))
        .bearer_auth(&bob_n2_cfg.contact_write_token)
        .json(&probe_req)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(r_n2.status, EnvelopeAcceptStatus::Accepted);

    // 拉取 N1 得到 N1 专属 ack_token
    let inbox_n1: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_n1_cfg.read_token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    let n1_item = inbox_n1
        .items
        .iter()
        .find(|i| i.delivery_id == probe_dlv)
        .unwrap();

    // 4a. 错节点清理凭据：拿 N1 的 ack_token 去清理 N2 必须返回 403 Forbidden
    let wrong_node_resp = raw_http
        .post(format!("{}{}", env.n2_url, PATH_POST_RECEIPTS))
        .bearer_auth(&bob_n2_cfg.ack_token)
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: "relay-n2-selfhost".into(),
            mailbox_handle: bob.mailbox.clone(),
            delivery_id: probe_dlv.clone(),
            ack_token: n1_item.ack_token.clone(),
        })
        .send()
        .unwrap();
    assert_eq!(
        wrong_node_resp.status().as_u16(),
        403,
        "N1 的 ack_token 用于 N2 必须被 403 拒绝"
    );

    // 4b. 他设备清理凭据：拿 Charlie 设备的 Ack 令牌去清理 Bob 信箱必须返回 403 Forbidden
    let wrong_device_resp = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_RECEIPTS))
        .bearer_auth(&charlie_n1_cfg.ack_token)
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: "relay-n1-selfhost".into(),
            mailbox_handle: bob.mailbox.clone(),
            delivery_id: probe_dlv.clone(),
            ack_token: n1_item.ack_token.clone(),
        })
        .send()
        .unwrap();
    assert_eq!(
        wrong_device_resp.status().as_u16(),
        403,
        "他设备 Ack 令牌清理 B 信箱必须被 403 拒绝"
    );

    // 正常用 B 自身 N1 凭据清理 N1 副本后，重传同副本不得复活
    let ok_ack = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_RECEIPTS))
        .bearer_auth(&bob_n1_cfg.ack_token)
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: "relay-n1-selfhost".into(),
            mailbox_handle: bob.mailbox.clone(),
            delivery_id: probe_dlv.clone(),
            ack_token: n1_item.ack_token.clone(),
        })
        .send()
        .unwrap();
    assert!(ok_ack.status().is_success());

    let replay_resp: PostEnvelopeResponse = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
        .bearer_auth(&bob_n1_cfg.contact_write_token)
        .json(&probe_req)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        replay_resp.status,
        EnvelopeAcceptStatus::AlreadyAcknowledged,
        "签收后重传同副本必须命中墓碑并报 AlreadyAcknowledged"
    );
    let inbox_after_replay: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_n1_cfg.read_token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        !inbox_after_replay
            .items
            .iter()
            .any(|i| i.delivery_id == probe_dlv),
        "已签收副本重传后绝不得复活出现在收件箱"
    );

    // 清理 N2 上的探测信封以免干扰后续真实消息
    let inbox_n2: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n2_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_n2_cfg.read_token)
        .send()
        .unwrap()
        .json()
        .unwrap();
    if let Some(n2_item) = inbox_n2.items.iter().find(|i| i.delivery_id == probe_dlv) {
        let _ = raw_http
            .post(format!("{}{}", env.n2_url, PATH_POST_RECEIPTS))
            .bearer_auth(&bob_n2_cfg.ack_token)
            .json(&PostReceiptRequest {
                version: PROTOCOL_VERSION,
                relay_id: "relay-n2-selfhost".into(),
                mailbox_handle: bob.mailbox.clone(),
                delivery_id: probe_dlv.clone(),
                ack_token: n2_item.ack_token.clone(),
            })
            .send();
    }

    // 5. 单站可达仍可收（停 N1，仅留 N2）
    env.stop_n1();
    let m2 = alice
        .client_mut()
        .send_text_message(&conv_id, "T03_ONLY_N2_SURVIVES", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    let bob_msgs: Vec<_> = bob
        .client()
        .get_messages(&conv_id, None, 50)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(bob_msgs.len(), 2);
    assert_eq!(bob_msgs[1].body, "T03_ONLY_N2_SURVIVES");
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m2.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 6. 双站均停：绝不得假报“已寄存”
    env.stop_n2();
    let m3 = alice
        .client_mut()
        .send_text_message(&conv_id, "T03_BOTH_DOWN_NEVER_ACCEPTED", false)
        .unwrap();
    let rep_down = alice.client_mut().sync_now().unwrap();
    assert_eq!(rep_down.outbox_accepted, 0);
    assert!(!rep_down.relay_errors.is_empty());
    let mv3 = alice
        .client()
        .get_message_view(&m3.message_id)
        .unwrap()
        .unwrap();
    assert_ne!(mv3.delivery_state, MessageDeliveryState::RelayAccepted);
    assert_ne!(mv3.delivery_state, MessageDeliveryState::DeviceDelivered);
    assert_eq!(mv3.delivery_state, MessageDeliveryState::RetryableFailure);
    assert_eq!(mv3.delivery_label, "暂未寄存");

    alice.close_client();
    bob.close_client();
    charlie.close_client();
    env.shutdown();
}

// =========================================================================
// T04｜七天边界：到期前 1 分钟可取、过期拒读、不续期、本地历史可读、回收滞后可观测
// =========================================================================

#[test]
fn t04_seven_day_hard_boundary_and_no_ttl_extension() {
    let mut env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let raw_http = env.build_raw_http_client();

    let mut alice = env.create_user("Alice", transport.clone(), "t04_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t04_grp");
    let conv_id = env.make_verified_friends(&mut alice, &mut bob);
    let bob_n1_read = bob
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap()
        .read_token;

    // 1. A 发消息 m1，B 离线；推进时钟至 7 天到期前 1 分钟 -> B 仍可完整补收
    let m1 = alice
        .client_mut()
        .send_text_message(&conv_id, "T04_FETCHABLE_ONE_MINUTE_BEFORE_EXPIRY", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    env.clock.advance_ms(MAX_ENVELOPE_TTL_MS - 60_000);
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m1.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 2. A 发消息 m2（固定到期时间 = now + 7d），此时仅 N1 在线，N2 离线
    env.stop_n2();
    let m2 = alice
        .client_mut()
        .send_text_message(&conv_id, "T04_EXPIRES_AFTER_7D_NO_RENEWAL", false)
        .unwrap();
    let orig_exp = m2.expires_at_ms;
    alice.client_mut().sync_now().unwrap();

    // 推进 3 天、重启 N1 并恢复 N2 让 A 换副本补投 N2 -> 验证绝不续期（effective_expires_at_ms <= orig_exp）
    env.clock.advance_ms(3 * 24 * 60 * 60 * 1_000);
    let mut limits = RelayLimits::default();
    limits.rate_limit_post_per_window = 50_000;
    limits.rate_limit_get_per_window = 50_000;
    limits.rate_limit_receipt_per_window = 50_000;
    limits.reclaim_interval_ms = 60_000; // 调大自动回收间隔以检验读路径先于回收即拒读
    env.restart_n1(limits.clone());
    env.restart_n2(limits);
    alice.reopen_client(env.core_clock(), transport.clone());
    alice.client_mut().sync_now().unwrap();

    let detail2 = alice
        .client()
        .get_message_delivery_detail(&m2.message_id)
        .unwrap();
    assert_eq!(
        detail2.expires_at_ms, orig_exp,
        "重启/重投/换副本绝不得延长固定到期时间"
    );
    for rep in &detail2.relay_replicas {
        if let Some(eff) = rep.effective_expires_at_ms {
            assert!(eff <= orig_exp, "驿站生效到期时间不得超过原始固定 7 天边界");
        }
    }

    // 3. 越过 7 天到期边界 +1 秒：
    //    (a) 诚实节点读路径在后台回收执行前即第一时间过滤拒读；
    //    (b) 手动触发 reclaim 记录 reclaim_lag_ms；
    //    (c) B 不可取 m2，但本地已收 m1 仍可读；
    //    (d) A 无凭证进入 ExpiredUnconfirmed（“未确认送达”），m1 保持 DeviceDelivered。
    env.clock.set_ms(orig_exp + 1_000);
    let inbox_expired: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_n1_read)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        inbox_expired.items.is_empty(),
        "越过 7 天边界后诚实节点读路径必须立即过滤不可取"
    );

    let reclaim_rep = env.n1.as_ref().unwrap().trigger_reclaim_now().unwrap();
    assert!(
        reclaim_rep.envelopes_deleted >= 1,
        "过期回收必须物理删除已到期信封"
    );
    assert!(
        reclaim_rep.lag_ms >= 1_000,
        "应真实记录过期回收滞后 reclaim_lag_ms"
    );

    bob.client_mut().sync_now().unwrap();
    let bob_msgs: Vec<_> = bob
        .client()
        .get_messages(&conv_id, None, 50)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(
        bob_msgs.len(),
        1,
        "B 过 7 天后不得再取到 m2，但本地已收 m1 仍可读"
    );
    assert_eq!(bob_msgs[0].body, "T04_FETCHABLE_ONE_MINUTE_BEFORE_EXPIRY");

    let rep_a_exp = alice.client_mut().sync_now().unwrap();
    assert!(rep_a_exp.expired_marked >= 1);
    let mv2 = alice
        .client()
        .get_message_view(&m2.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(mv2.delivery_state, MessageDeliveryState::ExpiredUnconfirmed);
    assert_eq!(mv2.delivery_label, "未确认送达");
    assert!(
        mv2.can_resend_as_new,
        "未确认送达允许用户手动作为新消息重发"
    );
    assert_eq!(
        alice
            .client()
            .get_message_view(&m1.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    alice.close_client();
    bob.close_client();
    env.shutdown();
}

// =========================================================================
// T05｜故障与配额：节点高水位拒新不挤旧、客户端空间不足不发回执、抖动恢复、撤销拒写、纯本地搜索
// =========================================================================

#[test]
fn t05_quota_high_watermark_storage_full_jitter_auth_and_local_search() {
    let mut lim_n1 = RelayLimits::default();
    lim_n1.max_total_storage_bytes = 6 * 1024; // 6 KiB 紧凑高水位
    lim_n1.rate_limit_post_per_window = 50_000;
    lim_n1.rate_limit_get_per_window = 50_000;
    lim_n1.rate_limit_receipt_per_window = 50_000;

    let mut lim_n2 = RelayLimits::default();
    lim_n2.rate_limit_post_per_window = 50_000;
    lim_n2.rate_limit_get_per_window = 50_000;
    lim_n2.rate_limit_receipt_per_window = 50_000;

    let env = DualRelayEnv::start_with_limits(lim_n1, lim_n2);
    let raw_http = env.build_raw_http_client();
    let http_base = env.build_http_transport();
    let controlled = ControlledRelayTransport::new(http_base.clone());

    let mut alice = env.create_user("Alice", controlled.clone(), "t05_grp");
    let mut bob = env.create_user("Bob", controlled.clone(), "t05_grp");
    let conv_id = env.make_verified_friends(&mut alice, &mut bob);

    // 1. 驿站 N1 高水位满盘：拒收新信（HTTP 507 quota_exceeded）且绝不挤掉旧信！
    let fill_mbx = "mbx_t05_quota_probe";
    let fill_write = env.mint_token_for(
        true,
        fill_mbx,
        None,
        CapabilityScope::Write {
            grant: WriteGrantKind::Contact,
        },
        MAX_ENVELOPE_TTL_MS,
    );
    let fill_read = env.mint_token_for(
        true,
        fill_mbx,
        Some("dev_quota_probe"),
        CapabilityScope::Read,
        MAX_ENVELOPE_TTL_MS,
    );
    let fill_ack = env.mint_token_for(
        true,
        fill_mbx,
        Some("dev_quota_probe"),
        CapabilityScope::Ack,
        MAX_ENVELOPE_TTL_MS,
    );
    let chunk = vec![0x5Au8; 2048];
    let mut accepted_ids = Vec::new();
    let mut saw_507 = false;
    for i in 0..8 {
        let dlv = format!("dlv_quota_{i:02}");
        let req = PostEnvelopeRequest::from_ciphertext(
            &dlv,
            fill_mbx,
            env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
            &chunk,
        );
        let resp = raw_http
            .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
            .bearer_auth(&fill_write)
            .json(&req)
            .send()
            .unwrap();
        if resp.status().as_u16() == 507 {
            let err_body: weiyi_protocol::ApiErrorResponse = resp.json().unwrap();
            assert_eq!(err_body.error_code, ErrorCode::QuotaExceeded);
            saw_507 = true;
            break;
        }
        assert!(resp.status().is_success());
        accepted_ids.push(dlv);
    }
    assert!(saw_507, "N1 超过高水位后必须返回 507 quota_exceeded 拒新");
    assert!(!accepted_ids.is_empty());

    // 校验先前已接纳的旧信一条都没被挤掉！
    let quota_inbox: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&fill_read)
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(
        quota_inbox.items.len(),
        accepted_ids.len(),
        "节点满盘高水位拒新时绝不得挤掉已接纳未到期旧信"
    );
    for item in &quota_inbox.items {
        let _ = raw_http
            .post(format!("{}{}", env.n1_url, PATH_POST_RECEIPTS))
            .bearer_auth(&fill_ack)
            .json(&PostReceiptRequest {
                version: PROTOCOL_VERSION,
                relay_id: "relay-n1-selfhost".into(),
                mailbox_handle: fill_mbx.into(),
                delivery_id: item.delivery_id.clone(),
                ack_token: item.ack_token.clone(),
            })
            .send();
    }

    // 2. 客户端空间不足：发侧拒发并提示“空间不足，尚未保存”；收侧落库失败不发回执也不清节点副本
    alice
        .client_mut()
        .set_failpoint(Failpoint::SimulateStorageFull);
    let send_full_err = alice
        .client_mut()
        .send_text_message(&conv_id, "SHOULD_NOT_SAVE", false)
        .unwrap_err();
    assert_eq!(send_full_err.stable_code(), "storage_full");
    assert!(send_full_err.to_string().contains("空间不足，尚未保存"));
    alice.client_mut().set_failpoint(Failpoint::None);

    let m_ok = alice
        .client_mut()
        .send_text_message(&conv_id, "T05_LOCAL_SEARCH_UNIQUE_NEEDLE_77123", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    bob.client_mut()
        .set_failpoint(Failpoint::SimulateStorageFull);
    let recv_full_err = bob.client_mut().sync_now().unwrap_err();
    assert_eq!(recv_full_err.stable_code(), "storage_full");
    // A 同步不得收到错误成功回执
    alice.client_mut().sync_now().unwrap();
    assert_ne!(
        alice
            .client()
            .get_message_view(&m_ok.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered,
        "收件端空间不足时绝不得发出成功回执"
    );

    // 解除空间不足，并注入网络抖动 3 次失败后自动恢复
    bob.client_mut().set_failpoint(Failpoint::None);
    controlled.inject_jitter_failures(3);
    let jitter_rep = bob.client_mut().sync_now().unwrap();
    assert!(
        !jitter_rep.relay_errors.is_empty(),
        "抖动期间应记录瞬时网络错误"
    );
    // 抖动结束后重试一次恢复收件与回执
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m_ok.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered,
        "网络抖动恢复后应补收成功并升级至已收到"
    );

    // 3. 未知身份 / 撤销令牌拒写
    let bad_tok_resp = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
        .bearer_auth("wycap1.invalid_unknown_token.sig")
        .json(&PostEnvelopeRequest::from_ciphertext(
            "dlv_unknown_auth",
            &bob.mailbox,
            env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
            b"denied",
        ))
        .send()
        .unwrap();
    assert_eq!(bad_tok_resp.status().as_u16(), 401);

    let revoked_claims = weiyi_protocol::CapabilityClaims {
        version: PROTOCOL_VERSION,
        token_id: "tok_t05_revoked_001".into(),
        key_version: 1,
        relay_id: "relay-n1-selfhost".into(),
        mailbox_handle: bob.mailbox.clone(),
        device_id: None,
        scope: CapabilityScope::Write {
            grant: WriteGrantKind::TempInvite { max_envelopes: 2 },
        },
        issued_at_ms: env.clock.now_ms().saturating_sub(1000),
        expires_at_ms: env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
        max_payload_bytes: Some(64 * 1024),
    };
    let revoked_tok = env
        .n1
        .as_ref()
        .unwrap()
        .mint_capability_token(revoked_claims)
        .unwrap();
    env.n1
        .as_ref()
        .unwrap()
        .revoke_token(&RevocationEntry {
            token_id: "tok_t05_revoked_001".into(),
            mailbox_handle: bob.mailbox.clone(),
            revoked_at_ms: env.clock.now_ms(),
            expires_at_ms: env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
            reason: RevocationReason::InviteCancelled,
        })
        .unwrap();
    let revoked_resp = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
        .bearer_auth(&revoked_tok)
        .json(&PostEnvelopeRequest::from_ciphertext(
            "dlv_revoked_invite",
            &bob.mailbox,
            env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
            b"revoked-denied",
        ))
        .send()
        .unwrap();
    assert_eq!(
        revoked_resp.status().as_u16(),
        401,
        "已撤销邀请令牌必须被 401 Unauthorized 拒写"
    );

    // 4. 私密搜索只在本地 SQLCipher 执行，绝不请求驿站（且驿站无任何搜索端点）
    bob.client_mut().set_offline_mode(true);
    let hits = bob
        .client()
        .search_local_messages("UNIQUE_NEEDLE_77123", None, 20)
        .unwrap();
    assert_eq!(hits.len(), 1, "完全离线状态下本地加密库搜索仍应精确命中");
    let relay_search = raw_http
        .get(format!("{}/v1/search?q=UNIQUE_NEEDLE_77123", env.n1_url))
        .send()
        .unwrap();
    assert!(
        matches!(relay_search.status().as_u16(), 400 | 404),
        "驿站绝不提供任何搜索端点，应以 400/404 拒绝，实际 HTTP {}",
        relay_search.status().as_u16()
    );

    alice.close_client();
    bob.close_client();
    env.shutdown();
}

// =========================================================================
// T06｜独立网络：清除全部默认推荐节点，仅凭自托管 HTTPS 邀请地址完成单聊与容灾
// =========================================================================

#[test]
fn t06_independent_network_zero_official_relays() {
    let mut env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();

    let mut alice = env.create_user("Alice", transport.clone(), "t06_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t06_grp");

    // 先写入一个模拟“官方默认推荐节点”，再显式彻底清空，验证零官方节点也能完整运行
    for user in [&mut alice, &mut bob] {
        user.client_mut()
            .upsert_relay(LocalRelayConfig {
                relay_id: "official-default-dead".into(),
                base_url: "https://127.0.0.1:1".into(),
                mailbox_handle: "mbx_official_dead".into(),
                read_token: "dead_r".into(),
                ack_token: "dead_a".into(),
                contact_write_token: "dead_w".into(),
                group_write_token: None,
                group_receipt_write_token: None,
                priority: 99,
                is_default_recommended: true,
                enabled: true,
            })
            .unwrap();
        let cleared = user
            .client_mut()
            .clear_default_recommended_relays()
            .unwrap();
        assert_eq!(cleared, 1);
        assert!(
            user.client()
                .list_relays()
                .unwrap()
                .iter()
                .all(|r| !r.is_default_recommended),
            "必须清除全部默认推荐节点"
        );
    }

    // 仅凭自托管 HTTPS 节点地址（经邀请口令携带）完成加友与双向收发
    let conv_id = env.make_verified_friends(&mut alice, &mut bob);
    let m_ab = alice
        .client_mut()
        .send_text_message(&conv_id, "T06_SELFHOST_A_TO_B", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m_ab.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 停掉 N1 仍可经 N2 双向收发
    env.stop_n1();
    let m_ba = bob
        .client_mut()
        .send_text_message(&conv_id, "T06_SELFHOST_B_TO_A_VIA_N2", false)
        .unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    assert_eq!(
        bob.client()
            .get_message_view(&m_ba.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 两站均停：明确报错绝不假装成功
    env.stop_n2();
    let m_fail = alice
        .client_mut()
        .send_text_message(&conv_id, "T06_BOTH_STOPPED_MUST_FAIL", false)
        .unwrap();
    let rep = alice.client_mut().sync_now().unwrap();
    assert_eq!(rep.outbox_accepted, 0);
    assert!(!rep.relay_errors.is_empty());
    let mv = alice
        .client()
        .get_message_view(&m_fail.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(mv.delivery_state, MessageDeliveryState::RetryableFailure);

    alice.close_client();
    bob.close_client();
    env.shutdown();
}

// =========================================================================
// T07｜隐私与身份：唯一明文标记四面零命中扫描 + 身份指纹变更暂停自动发送
// =========================================================================

#[test]
fn t07_privacy_canary_zero_plaintext_and_identity_change_pause() {
    let log_buf = ensure_log_capture_initialized();
    let canary = "WEIYI_CANARY_T07_SECRET_99182";

    let mut env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let mut alice = env.create_user("Alice", transport.clone(), "t07_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t07_grp");
    let conv_id = env.make_verified_friends(&mut alice, &mut bob);
    let _ = bob.client_mut().poll_events(256);

    // 清空前序日志缓冲后发送携带唯一明文金丝雀的消息
    log_buf.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let m = alice
        .client_mut()
        .send_text_message(&conv_id, &format!("机密文本 {canary} 请验证零泄漏"), false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    // 在信封仍驻留于 N1/N2 驿站队列期间先扫一遍磁盘文件（证明驿站落盘密文绝不含明文！）
    let n1_db = env.n1_db_path();
    let n2_db = env.n2_db_path();
    assert_eq!(
        scan_db_bundle_for_canary(&n1_db, canary),
        0,
        "信封暂存期间驿站 N1 数据库文件及 WAL 绝不得存在明文"
    );
    assert_eq!(
        scan_db_bundle_for_canary(&n2_db, canary),
        0,
        "信封暂存期间驿站 N2 数据库文件及 WAL 绝不得存在明文"
    );

    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&m.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 1. 扫描通知事件载荷：零明文正文命中，固定“收到新消息”
    let events = bob.client_mut().poll_events(256);
    let events_json = serde_json::to_string(&events).unwrap();
    assert!(
        !events_json.contains(canary),
        "通知预览/事件载荷绝不得包含聊天明文金丝雀"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            CoreEvent::MessageReceived { notification_body, .. } if notification_body == "收到新消息"
        )),
        "收件事件必须使用固定脱敏文案“收到新消息”"
    );

    // 2. 扫描真实 weiyi-relay 结构化日志：零明文命中
    let relay_logs =
        String::from_utf8_lossy(&log_buf.lock().unwrap_or_else(|e| e.into_inner())).into_owned();
    assert!(
        !relay_logs.contains(canary),
        "驿站日志绝不得出现任何聊天明文标记"
    );

    // 3. 停机落盘 WAL checkpoint 后再次扫描 N1 与 N2 SQLite 磁盘文件：零明文命中
    env.stop_n1();
    env.stop_n2();
    assert_eq!(
        scan_db_bundle_for_canary(&n1_db, canary),
        0,
        "驿站 N1 数据库文件及 WAL 中绝不得存在明文"
    );
    assert_eq!(
        scan_db_bundle_for_canary(&n2_db, canary),
        0,
        "驿站 N2 数据库文件及 WAL 中绝不得存在明文"
    );

    // 4. 关闭并扫描未解锁的客户端 A 与 B SQLCipher 磁盘文件（主文件 + WAL + SHM）：零明文命中
    let alice_db = alice.db_path.clone();
    let bob_db = bob.db_path.clone();
    alice.close_client();
    bob.close_client();
    assert_eq!(
        scan_db_bundle_for_canary(&alice_db, canary),
        0,
        "未解锁的发送端 SQLCipher 磁盘文件中绝不得存在明文"
    );
    assert_eq!(
        scan_db_bundle_for_canary(&bob_db, canary),
        0,
        "未解锁的接收端 SQLCipher 磁盘文件中绝不得存在明文"
    );

    // 5. 身份指纹变更暂停自动发送，必须人工重新核验后才可恢复发送
    alice.reopen_client(env.core_clock(), transport.clone());
    let new_fake_pub = STANDARD.encode([0xEEu8; 32]);
    let changed = alice
        .client_mut()
        .flag_contact_identity_changed(&bob.identity_id, &new_fake_pub)
        .unwrap();
    assert_eq!(changed.trust_state, ContactTrustState::IdentityChanged);
    let new_fp = changed.pending_new_safety_fingerprint.clone().unwrap();

    let paused_err = alice
        .client_mut()
        .send_text_message(&conv_id, "SHOULD_PAUSE_ON_FP_CHANGE", false)
        .unwrap_err();
    assert_eq!(paused_err.stable_code(), "identity_changed");

    // 人工确认核对新安全指纹后恢复可发送
    let verified = alice
        .client_mut()
        .verify_contact_fingerprint(&bob.identity_id, &new_fp)
        .unwrap();
    assert_eq!(verified.trust_state, ContactTrustState::Verified);
    let resumed = alice
        .client_mut()
        .send_text_message(&conv_id, "RESUMED_AFTER_MANUAL_REVERIFY", false)
        .unwrap();
    assert_eq!(resumed.delivery_state, MessageDeliveryState::Pending);

    alice.close_client();
    env.shutdown();
}

// =========================================================================
// T08｜邀请与身份：接受只出现一次、拒后重邀可入、第三人转用被拒、20 人上限（含预留名额）
// =========================================================================

#[test]
fn t08_group_invite_reject_refresh_hijack_and_20_member_cap() {
    let env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();

    let mut alice = env.create_user("Alice", transport.clone(), "t08_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t08_grp");
    let mut charlie = env.create_user("Charlie", transport.clone(), "t08_grp");
    let mut dave = env.create_user("Dave", transport.clone(), "t08_grp");

    let _ = env.make_verified_friends(&mut alice, &mut bob);
    let _ = env.make_verified_friends(&mut alice, &mut charlie);
    let _ = env.make_verified_friends(&mut alice, &mut dave);

    // 1. A 建群邀 B、C；B 接受只出现一次
    let grp = alice
        .client_mut()
        .create_group(
            "T08家庭群",
            &[bob.identity_id.clone(), charlie.identity_id.clone()],
        )
        .unwrap();
    let group_id = grp.group_id.clone();
    let grp_conv_id = grp.conversation_id.clone();
    alice.client_mut().sync_now().unwrap();

    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut bob, &mut []);
    let detail_after_b = alice.client().get_group_detail(&group_id).unwrap();
    assert_eq!(detail_after_b.active_member_count, 2);
    assert_eq!(
        detail_after_b
            .members
            .iter()
            .filter(|m| m.identity_id == bob.identity_id)
            .count(),
        1,
        "B 接受入群后在成员表中只能出现一次"
    );

    // 2. C 拒绝邀请后不是群成员且不可读群文；A 刷新重邀后 C 接受并成功入群
    charlie.client_mut().sync_now().unwrap();
    let c_inv = charlie
        .client()
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.kind == "group_incoming" && i.group_id.as_deref() == Some(&group_id))
        .unwrap();
    charlie
        .client_mut()
        .reject_group_invite(&group_id, &c_inv.invite_id)
        .unwrap();
    charlie.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();

    alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T08_BEFORE_C_JOIN", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();
    assert!(
        charlie.client().get_group_detail(&group_id).is_err(),
        "C 拒绝邀请后不应成为群成员或拥有群会话"
    );

    // A 刷新重新邀请 C
    let c_inv2 = alice
        .client_mut()
        .invite_to_group(&group_id, &charlie.identity_id)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    // 3. 第三人 D 盗用/转用群主 A 真实签发给 C 的签名群邀请 -> 必须被密码学受邀者绑定校验拒绝！
    let stolen_invite: SignedGroupInvite = {
        let conn = rusqlite::Connection::open(&alice.db_path).unwrap();
        let hex_key = alice.key.to_hex();
        conn.pragma_update(None, "key", format!("x'{hex_key}'"))
            .unwrap();
        let raw_json: String = conn
            .query_row(
                "SELECT payload_json FROM invites WHERE invite_id = ?1",
                rusqlite::params![&c_inv2.invite_id],
                |r| r.get(0),
            )
            .expect("读取 A 真实签发给 C 的群邀请失败");
        serde_json::from_str(&raw_json).unwrap()
    };
    assert_eq!(
        stolen_invite.payload.invitee_identity_id,
        charlie.identity_id
    );
    let hijack_err = dave
        .client_mut()
        .try_accept_raw_signed_group_invite(&stolen_invite)
        .unwrap_err();
    assert!(
        matches!(
            hijack_err,
            CoreError::Protocol(_) | CoreError::InvalidInviteOrRoute(_)
        ),
        "D 转用群主真实签发给 C 的群邀请必须被受邀者绑定校验拒绝，实际: {hijack_err:?}"
    );
    assert!(dave.client().get_group_detail(&group_id).is_err());

    // C 正常接受新邀请加入群聊
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut charlie, &mut [&mut bob]);
    assert_eq!(
        alice
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .active_member_count,
        3
    );

    // 4. 20 人硬上限校验（当前 3 名活跃成员 A/B/C + D 与 16 名额外已验证联系人发待处理邀请占满 20 名额，第 21 人被拒）
    alice
        .client_mut()
        .invite_to_group(&group_id, &dave.identity_id)
        .unwrap();
    let mut extras = Vec::new();
    for i in 5..=21 {
        let mut u = env.create_user(&format!("U{i:02}"), transport.clone(), "t08_grp");
        let _ = env.make_verified_friends(&mut alice, &mut u);
        extras.push(u);
    }
    // 已有 3 active + 1 pending(D) = 4；再邀 16 人达到正好 20 个已占用名额
    for u in &extras[..16] {
        alice
            .client_mut()
            .invite_to_group(&group_id, &u.identity_id)
            .expect("未满 20 名额前邀请应成功");
    }
    let detail_20 = alice.client().get_group_detail(&group_id).unwrap();
    assert_eq!(
        detail_20.active_member_count + detail_20.pending_invite_count,
        MAX_GROUP_MEMBERS
    );

    // 第 21 人必须被拒（含待处理邀请预留名额校验）
    let cap_err = alice
        .client_mut()
        .invite_to_group(&group_id, &extras[16].identity_id)
        .unwrap_err();
    assert!(matches!(cap_err, CoreError::GroupCapacityReached));
    assert_eq!(cap_err.stable_code(), "group_capacity_reached");

    for mut u in extras {
        u.close_client();
    }
    alice.close_client();
    bob.close_client();
    charlie.close_client();
    dave.close_client();
    env.shutdown();
}

// =========================================================================
// T09｜离线群收件：1/2 -> C 在 7 天内回线双站重复推仅落 1 条、未读 +1 -> 2/2（无已读人数）
// =========================================================================

#[test]
fn t09_offline_group_delivery_1_of_2_to_2_of_2_no_read_receipt() {
    let env = DualRelayEnv::start_default();
    let http_base = env.build_http_transport();
    let controlled = ControlledRelayTransport::new(http_base);

    let mut alice = env.create_user("Alice", controlled.clone(), "t09_grp");
    let mut bob = env.create_user("Bob", controlled.clone(), "t09_grp");
    let mut charlie = env.create_user("Charlie", controlled.clone(), "t09_grp");

    let _ = env.make_verified_friends(&mut alice, &mut bob);
    let _ = env.make_verified_friends(&mut alice, &mut charlie);

    let grp = alice
        .client_mut()
        .create_group(
            "T09三人离线群",
            &[bob.identity_id.clone(), charlie.identity_id.clone()],
        )
        .unwrap();
    let group_id = grp.group_id.clone();
    let grp_conv_id = grp.conversation_id.clone();

    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut bob, &mut []);
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut charlie, &mut [&mut bob]);

    let bob_grp_conv = bob.group_conv_id(&group_id);
    let charlie_grp_conv = charlie.group_conv_id(&group_id);

    // 清零各成员历史未读
    bob.client_mut()
        .mark_conversation_read(&bob_grp_conv)
        .unwrap();
    charlie
        .client_mut()
        .mark_conversation_read(&charlie_grp_conv)
        .unwrap();

    // C 离线；A 发群消息并同步到双驿站
    charlie.client_mut().set_offline_mode(true);
    let gm = alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T09_GROUP_MSG_C_OFFLINE", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    // 验证群定向回执不广播：记录 B 同步前 C 的信箱投递数
    controlled.reset_post_counts();
    bob.client_mut().sync_now().unwrap();
    assert_eq!(
        controlled.post_count_for_mailbox(&charlie.mailbox),
        0,
        "B 发出的群已保存回执严禁广播投递给 C"
    );
    assert!(
        controlled.post_count_for_mailbox(&alice.mailbox) >= 2,
        "B 的群回执应定向发往原发送者 A 的双驿站专用路由"
    );

    // A 同步后应见 1/2 台成员设备已收到
    alice.client_mut().sync_now().unwrap();
    let mv_mid = alice
        .client()
        .get_message_view(&gm.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(mv_mid.delivered_count, 1);
    assert_eq!(mv_mid.total_recipients, 2);
    assert_eq!(mv_mid.delivery_label, "1/2 台成员设备已收到");
    assert!(
        !mv_mid.delivery_label.contains("已读"),
        "首版严禁任何已读人数文案"
    );

    // 验证 B 标记本机已读绝不产生外发回执（零已读回执）
    controlled.reset_post_counts();
    bob.client_mut()
        .mark_conversation_read(&bob_grp_conv)
        .unwrap();
    let bob_after_read = bob.client_mut().sync_now().unwrap();
    assert_eq!(
        bob_after_read.outbox_accepted, 0,
        "标记本机已读严禁发送已读回执"
    );

    // 推进 3 天（在 7 天窗口内），C 恢复上线并同时从 N1/N2 拉取重复副本
    env.clock.advance_ms(3 * 24 * 60 * 60 * 1_000);
    charlie.client_mut().set_offline_mode(false);
    let rep_c = charlie.client_mut().sync_now().unwrap();
    assert_eq!(rep_c.inbox_committed, 1, "C 双站重推只能落 1 条");
    assert!(rep_c.inbox_deduplicated >= 1, "C 第二站副本必须命中去重");

    let c_msgs: Vec<_> = charlie
        .client()
        .get_messages(&charlie_grp_conv, None, 50)
        .unwrap()
        .items
        .into_iter()
        .filter(|m| !m.is_system)
        .collect();
    assert_eq!(c_msgs.len(), 1);
    assert_eq!(c_msgs[0].body, "T09_GROUP_MSG_C_OFFLINE");
    let c_conv = charlie
        .client()
        .list_conversations(50, 0)
        .unwrap()
        .into_iter()
        .find(|c| c.conversation_id == charlie_grp_conv)
        .unwrap();
    assert_eq!(c_conv.unread_count, 1, "C 回线双站重推未读只能 +1");

    // A 同步后升至 2/2 台成员设备已收到
    alice.client_mut().sync_now().unwrap();
    let mv_done = alice
        .client()
        .get_message_view(&gm.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(mv_done.delivered_count, 2);
    assert_eq!(mv_done.total_recipients, 2);
    assert_eq!(mv_done.delivery_label, "2/2 台成员设备已收到");
    assert_eq!(
        mv_done.delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    alice.close_client();
    bob.close_client();
    charlie.close_client();
    env.shutdown();
}

// =========================================================================
// T10｜成员权限负例：D 不可解入群前旧文；移 B 后 A/C/D 可解新文、B 拿密文不可解但留历史；普通成员移人被拒
// =========================================================================

fn assert_mls_cannot_open_application(user: &UserFixture, stored: &[u8]) {
    use weiyi_core::mls::{load_mls_group, process_mls_message};
    let weiyi_protocol::CiphertextContainer::MlsApplication { group_id_hint_b64, mls_message_b64 } =
        serde_json::from_slice(stored).expect("expected a valid application container")
        else { panic!("expected application data, not a group control message") };
    let mut conn = rusqlite::Connection::open(&user.db_path).unwrap();
    conn.pragma_update(None, "key", format!("x'{}'", user.key.to_hex())).unwrap();
    let tx = conn.transaction().unwrap();
    let mut group = load_mls_group(&tx, &STANDARD.decode(group_id_hint_b64).unwrap()).unwrap();
    let result = process_mls_message(&tx, &mut group, &STANDARD.decode(mls_message_b64).unwrap());
    assert!(matches!(result, Err(CoreError::Mls(_))), "expected rejection by OpenMLS itself");
    tx.rollback().unwrap();
}

fn exact_n1_copy(sender: &UserFixture, msg: &str, target: &str, inbox: &GetInboxResponse) -> Vec<u8> {
    let conn = rusqlite::Connection::open_with_flags(&sender.db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    conn.pragma_update(None, "key", format!("x'{}'", sender.key.to_hex())).unwrap();
    let (delivery, frozen): (String, Vec<u8>) = conn.query_row(
        "SELECT delivery_id, ciphertext_blob FROM outbox WHERE message_id=?1 AND target_device_id=?2 AND relay_id='relay-n1-selfhost'",
        rusqlite::params![msg, target], |r| Ok((r.get(0)?,r.get(1)?))
    ).expect("missing frozen sender copy for this message and recipient");
    let item = inbox.items.iter().find(|i| i.delivery_id == delivery).expect("N1 missing exact delivery");
    let received = STANDARD.decode(&item.ciphertext_b64).unwrap();
    assert_eq!(weiyi_protocol::sha256_hex(&received), weiyi_protocol::sha256_hex(&frozen));
    received
}

#[test]
fn t10_group_permissions_pre_join_unreadable_removal_pcs_and_non_owner_denied() {
    let env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();
    let raw_http = env.build_raw_http_client();

    let mut alice = env.create_user("Alice", transport.clone(), "t10_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t10_grp");
    let mut charlie = env.create_user("Charlie", transport.clone(), "t10_grp");
    let mut dave = env.create_user("Dave", transport.clone(), "t10_grp");

    let _ = env.make_verified_friends(&mut alice, &mut bob);
    let _ = env.make_verified_friends(&mut alice, &mut charlie);
    let _ = env.make_verified_friends(&mut alice, &mut dave);

    let grp = alice
        .client_mut()
        .create_group(
            "T10权限测试群",
            &[bob.identity_id.clone(), charlie.identity_id.clone()],
        )
        .unwrap();
    let group_id = grp.group_id.clone();
    let grp_conv_id = grp.conversation_id.clone();

    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut bob, &mut []);
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut charlie, &mut [&mut bob]);

    // 1. D 入群前 A 发旧文，并截获该旧文在 N1 上的原始外层密文供后续直接向 D 投递攻击验证！
    let pre_msg = alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T10_PRE_JOIN_HISTORY_SECRET", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    let bob_n1_read = bob
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap()
        .read_token;
    let pre_inbox: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&bob_n1_read)
        .send()
        .unwrap()
        .json()
        .unwrap();
    let stolen_pre_join_ct = exact_n1_copy(&alice, &pre_msg.message_id, &bob.device_id, &pre_inbox);

    bob.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&pre_msg.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 2. 邀请并加入 D；将截获的入群前旧密文直接注入 D 的信箱，验证 OpenMLS 严格拒解旧文！
    alice
        .client_mut()
        .invite_to_group(&group_id, &dave.identity_id)
        .unwrap();
    accept_pending_group_invite_and_converge(
        &group_id,
        &mut alice,
        &mut dave,
        &mut [&mut bob, &mut charlie],
    );
    assert_mls_cannot_open_application(&dave, &stolen_pre_join_ct);

    let dave_n1_write = dave
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap()
        .contact_write_token;
    let inject_pre = PostEnvelopeRequest::from_ciphertext(
        "dlv_t10_pre_join_replay",
        &dave.mailbox,
        env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
        &stolen_pre_join_ct,
    );
    let r_inj = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
        .bearer_auth(&dave_n1_write)
        .json(&inject_pre)
        .send()
        .unwrap();
    assert!(r_inj.status().is_success());
    dave.client_mut().sync_now().unwrap();
    let bob_grp_conv = bob.group_conv_id(&group_id);
    let charlie_grp_conv = charlie.group_conv_id(&group_id);
    let dave_grp_conv = dave.group_conv_id(&group_id);
    assert!(
        !dave
            .client()
            .get_messages(&dave_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body.contains("T10_PRE_JOIN_HISTORY_SECRET")),
        "新成员 D 即使拿到入群前密文也绝不可解密旧文"
    );

    // 3. 普通成员 C 越权尝试移除 B -> 必须返回 PermissionDenied 且不改变成员表
    let epoch_before = alice
        .client()
        .get_group_detail(&group_id)
        .unwrap()
        .current_epoch;
    let perm_err = charlie
        .client_mut()
        .remove_group_member(&group_id, &bob.identity_id)
        .unwrap_err();
    assert!(matches!(perm_err, CoreError::PermissionDenied(_)));
    assert_eq!(
        charlie
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .active_member_count,
        4
    );
    assert_eq!(
        alice
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .current_epoch,
        epoch_before
    );

    // 4. 群主 A 移除 B 并提交新版本后发新消息；同时截取新版本密文直接喂给 B -> B 无法解密！
    alice
        .client_mut()
        .remove_group_member(&group_id, &bob.identity_id)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    let epoch_after = alice
        .client()
        .get_group_detail(&group_id)
        .unwrap()
        .current_epoch;
    assert!(
        epoch_after > epoch_before,
        "移除 B 后必须推进 OpenMLS Epoch"
    );

    // C、D 与 B 各自同步 Commit
    charlie.client_mut().sync_now().unwrap();
    dave.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    assert_eq!(
        bob.client()
            .get_group_detail(&group_id)
            .unwrap()
            .local_member_state,
        MemberState::Removed
    );
    // B 被移后不可再发群消息
    assert!(matches!(
        bob.client_mut()
            .send_text_message(&bob_grp_conv, "B_CANNOT_SEND", false),
        Err(CoreError::PermissionDenied(_))
    ));

    // A 在新 Epoch 发送测试密文
    let post_msg = alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T10_POST_REMOVE_SECRET_NEW_EPOCH", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    // 从 C 的 N1 收件箱截获该新 Epoch 密文，直接投递一份给被移除的 B 模拟截获密文攻击！
    let charlie_n1_read = charlie
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap()
        .read_token;
    let c_inbox: GetInboxResponse = raw_http
        .get(format!(
            "{}{}?cursor=0&limit=50",
            env.n1_url, PATH_GET_INBOX
        ))
        .bearer_auth(&charlie_n1_read)
        .send()
        .unwrap()
        .json()
        .unwrap();
    let post_ct_bytes = exact_n1_copy(&alice, &post_msg.message_id, &charlie.device_id, &c_inbox);
    assert_mls_cannot_open_application(&bob, &post_ct_bytes);

    let bob_n1_write = bob
        .client()
        .get_local_relay_config("relay-n1-selfhost")
        .unwrap()
        .unwrap()
        .contact_write_token;
    let feed_bob = PostEnvelopeRequest::from_ciphertext(
        "dlv_t10_post_remove_to_bob",
        &bob.mailbox,
        env.clock.now_ms() + MAX_ENVELOPE_TTL_MS,
        &post_ct_bytes,
    );
    let r_feed = raw_http
        .post(format!("{}{}", env.n1_url, PATH_POST_ENVELOPES))
        .bearer_auth(&bob_n1_write)
        .json(&feed_bob)
        .send()
        .unwrap();
    assert!(r_feed.status().is_success());

    // C、D 正常解密新消息；B 即使拿到密文也无法解密，但 B 本地历史仍可读！
    charlie.client_mut().sync_now().unwrap();
    dave.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();

    assert!(
        charlie
            .client()
            .get_messages(&charlie_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T10_POST_REMOVE_SECRET_NEW_EPOCH")
    );
    assert!(
        dave.client()
            .get_messages(&dave_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T10_POST_REMOVE_SECRET_NEW_EPOCH")
    );

    let bob_msgs = bob
        .client()
        .get_messages(&bob_grp_conv, None, 50)
        .unwrap()
        .items;
    assert!(
        !bob_msgs
            .iter()
            .any(|m| m.body.contains("T10_POST_REMOVE_SECRET_NEW_EPOCH")),
        "被移除的 B 拿到新 Epoch 密文后绝不可解密"
    );
    assert!(
        bob_msgs
            .iter()
            .any(|m| m.body == "T10_PRE_JOIN_HISTORY_SECRET"),
        "被移除的 B 本地已存历史必须保持可读"
    );

    alice.close_client();
    bob.close_client();
    charlie.close_client();
    dave.close_client();
    env.shutdown();
}

// =========================================================================
// T11｜群主离线与乱序：稳定成员互聊 + 恢复后连续两个变更 + 新版本消息早于 Commit 到达收敛一致
// =========================================================================

#[test]
fn t11_owner_offline_stable_chat_and_out_of_order_commit_convergence() {
    let env = DualRelayEnv::start_default();
    let http_base = env.build_http_transport();
    let controlled = ControlledRelayTransport::new(http_base);

    let mut alice = env.create_user("Alice", controlled.clone(), "t11_grp");
    let mut bob = env.create_user("Bob", controlled.clone(), "t11_grp");
    let mut charlie = env.create_user("Charlie", controlled.clone(), "t11_grp");
    let mut dave = env.create_user("Dave", controlled.clone(), "t11_grp");
    let mut erin = env.create_user("Erin", controlled.clone(), "t11_grp");

    let _ = env.make_verified_friends(&mut alice, &mut bob);
    let _ = env.make_verified_friends(&mut alice, &mut charlie);
    let _ = env.make_verified_friends(&mut alice, &mut dave);
    let _ = env.make_verified_friends(&mut alice, &mut erin);

    let grp = alice
        .client_mut()
        .create_group(
            "T11乱序收敛群",
            &[bob.identity_id.clone(), charlie.identity_id.clone()],
        )
        .unwrap();
    let group_id = grp.group_id.clone();
    let grp_conv_id = grp.conversation_id.clone();

    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut bob, &mut []);
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut charlie, &mut [&mut bob]);

    // 先由群主发出对 D 与 E 的入群邀请，令其到达 D、E
    alice
        .client_mut()
        .invite_to_group(&group_id, &dave.identity_id)
        .unwrap();
    alice
        .client_mut()
        .invite_to_group(&group_id, &erin.identity_id)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    dave.client_mut().sync_now().unwrap();
    erin.client_mut().sync_now().unwrap();

    let bob_grp_conv = bob.group_conv_id(&group_id);
    let charlie_grp_conv = charlie.group_conv_id(&group_id);

    // 1. 停掉群主 A：成员表稳定期间，B 与 C 仍正常加密互发群消息！
    alice.client_mut().set_offline_mode(true);
    let b_msg = bob
        .client_mut()
        .send_text_message(&bob_grp_conv, "T11_OWNER_OFFLINE_B_TO_C", false)
        .unwrap();
    bob.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    assert!(
        charlie
            .client()
            .get_messages(&charlie_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T11_OWNER_OFFLINE_B_TO_C")
    );
    assert_eq!(
        bob.client()
            .get_message_view(&b_msg.message_id)
            .unwrap()
            .unwrap()
            .delivered_count,
        1,
        "群主离线时在线成员 C 正常接收并回执"
    );

    // 2. 群主离线期间连续到达两个需群主提交的变更（D 接受入群 + E 接受入群）-> 保持待处理，不冲突
    let d_inv = dave
        .client()
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.group_id.as_deref() == Some(&group_id))
        .unwrap();
    let e_inv = erin
        .client()
        .list_pending_invites()
        .unwrap()
        .into_iter()
        .find(|i| i.group_id.as_deref() == Some(&group_id))
        .unwrap();
    dave.client_mut()
        .accept_group_invite(&group_id, &d_inv.invite_id)
        .unwrap();
    erin.client_mut()
        .accept_group_invite(&group_id, &e_inv.invite_id)
        .unwrap();
    dave.client_mut().sync_now().unwrap();
    erin.client_mut().sync_now().unwrap();
    assert!(
        dave.client().get_group_detail(&group_id).is_err(),
        "群主离线时 D 变更保持待处理"
    );
    assert!(
        erin.client().get_group_detail(&group_id).is_err(),
        "群主离线时 E 变更保持待处理"
    );

    // 3. 故意暂扣发往 C 的两个 MlsCommit，使新 Epoch 消息早于 Commit 到达 C！
    controlled.set_hold_commits_for_mailbox(&charlie.mailbox, true);

    // 群主恢复上线：顺序提交两个变更（不产生分叉），随后在最新 Epoch 发送消息
    let epoch_before = alice
        .client()
        .get_group_detail(&group_id)
        .unwrap()
        .current_epoch;
    alice.client_mut().set_offline_mode(false);
    let rep_owner = alice.client_mut().sync_now().unwrap();
    assert_eq!(
        rep_owner.group_ops_committed, 2,
        "群主恢复后必须顺序提交全部 2 个挂起变更"
    );
    let epoch_after = alice
        .client()
        .get_group_detail(&group_id)
        .unwrap()
        .current_epoch;
    assert_eq!(epoch_after, epoch_before + 2);

    alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T11_NEW_EPOCH_ARRIVES_BEFORE_COMMIT", true)
        .unwrap();
    alice.client_mut().sync_now().unwrap();

    // C 先同步：Commit 被暂扣，新 Epoch 应用消息先到达并进入有界 future_epoch_buffer
    charlie.client_mut().sync_now().unwrap();
    assert!(
        controlled.held_commit_count(&charlie.mailbox) >= 2,
        "应成功模拟两个 Commit 晚于新 Epoch 消息到达 C"
    );
    assert_eq!(
        charlie
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .current_epoch,
        epoch_before,
        "Commit 未到前 C 不得强行跳 Epoch"
    );

    // 放行被延迟的 Commit -> C 同步后顺序合并 2 个 Commit 并自动冲刷缓冲的新 Epoch 消息，全员收敛一致！
    controlled.set_hold_commits_for_mailbox(&charlie.mailbox, false);
    charlie.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    dave.client_mut().sync_now().unwrap();
    erin.client_mut().sync_now().unwrap();

    for member in [&alice, &bob, &charlie, &dave, &erin] {
        let d = member.client().get_group_detail(&group_id).unwrap();
        assert_eq!(
            d.current_epoch, epoch_after,
            "{} 必须收敛到同一 Epoch",
            member.name
        );
        assert_eq!(
            d.active_member_count, 5,
            "{} 必须收敛到一致的 5 名成员",
            member.name
        );
    }
    assert!(
        charlie
            .client()
            .get_messages(&charlie_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T11_NEW_EPOCH_ARRIVES_BEFORE_COMMIT"),
        "C 在 Commit 补齐后必须自动冲刷并解出早到的新 Epoch 消息"
    );

    alice.close_client();
    bob.close_client();
    charlie.close_client();
    dave.close_client();
    erin.close_client();
    env.shutdown();
}

// =========================================================================
// T12｜退群、单聊拉黑隔离、草稿隔离与群主禁退
// =========================================================================

#[test]
fn t12_leave_group_block_isolation_and_draft_isolation() {
    let env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();

    let mut alice = env.create_user("Alice", transport.clone(), "t12_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t12_grp");
    let mut charlie = env.create_user("Charlie", transport.clone(), "t12_grp");

    let dm_ab = env.make_verified_friends(&mut alice, &mut bob);
    let _ = env.make_verified_friends(&mut alice, &mut charlie);

    // A、B 在单聊先互发一条历史消息
    alice
        .client_mut()
        .send_text_message(&dm_ab, "T12_DM_HISTORY_KEEP", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();

    let grp = alice
        .client_mut()
        .create_group(
            "T12隔离测试群",
            &[bob.identity_id.clone(), charlie.identity_id.clone()],
        )
        .unwrap();
    let group_id = grp.group_id.clone();
    let grp_conv_id = grp.conversation_id.clone();
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut bob, &mut []);
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut charlie, &mut [&mut bob]);

    let bob_grp_conv = bob.group_conv_id(&group_id);
    let charlie_grp_conv = charlie.group_conv_id(&group_id);

    // 1. 群主尚有其他成员时禁止退群（首版不支持群主转让）
    assert!(matches!(
        alice.client_mut().request_leave_group(&group_id),
        Err(CoreError::PermissionDenied(_))
    ));
    assert!(
        !alice
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .can_leave
    );

    // 2. 普通成员 C 发起退群：立即禁发（LeavePending），群主提交后正式 Left 且不可读新文
    let c_leave = charlie.client_mut().request_leave_group(&group_id).unwrap();
    assert_eq!(c_leave.local_member_state, MemberState::LeavePending);
    assert!(!c_leave.can_send);
    assert!(matches!(
        charlie
            .client_mut()
            .send_text_message(&charlie_grp_conv, "C_SHOULD_BE_BLOCKED", false),
        Err(CoreError::PermissionDenied(_))
    ));

    charlie.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    assert_eq!(
        charlie
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .local_member_state,
        MemberState::Left
    );

    // 仅剩 2 人（A、B）仍保持群会话，绝不自动合并为单聊
    assert_eq!(
        alice
            .client()
            .get_group_detail(&group_id)
            .unwrap()
            .active_member_count,
        2
    );

    alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T12_AFTER_C_LEFT_SECRET", true)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();
    assert!(
        bob.client()
            .get_messages(&bob_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T12_AFTER_C_LEFT_SECRET")
    );
    assert!(
        !charlie
            .client()
            .get_messages(&charlie_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T12_AFTER_C_LEFT_SECRET")
    );

    // 3. B 拉黑 A 私聊：阻止新私聊，但不退共同群、不删双方已有历史记录！
    bob.client_mut().block_contact(&alice.identity_id).unwrap();
    assert!(matches!(
        bob.client_mut()
            .send_text_message(&dm_ab, "B_BLOCKED_DM", false),
        Err(CoreError::ContactBlocked(_))
    ));
    // A 即使再发单聊消息，B 侧也隔离不入库；而 A 自己的本地历史保持完好
    alice
        .client_mut()
        .send_text_message(&dm_ab, "A_DM_DROPPED_BY_BLOCK", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    assert!(
        !bob.client()
            .get_messages(&dm_ab, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "A_DM_DROPPED_BY_BLOCK")
    );
    assert!(
        alice
            .client()
            .get_messages(&dm_ab, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T12_DM_HISTORY_KEEP")
    );

    // 共同群聊不受单聊拉黑影响，B 仍在群中且可与 A 正常互发
    assert_eq!(
        bob.client()
            .get_group_detail(&group_id)
            .unwrap()
            .local_member_state,
        MemberState::Active
    );
    bob.client_mut()
        .send_text_message(&bob_grp_conv, "T12_GROUP_STILL_WORKS_AFTER_DM_BLOCK", true)
        .unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert!(
        alice
            .client()
            .get_messages(&grp_conv_id, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T12_GROUP_STILL_WORKS_AFTER_DM_BLOCK")
    );

    // 4. 单聊与群聊草稿严格隔离
    bob.client_mut().save_draft(&dm_ab, "草稿_仅单聊").unwrap();
    bob.client_mut()
        .save_draft(&bob_grp_conv, "草稿_仅群聊")
        .unwrap();
    assert_eq!(bob.client().get_draft(&dm_ab).unwrap(), "草稿_仅单聊");
    assert_eq!(
        bob.client().get_draft(&bob_grp_conv).unwrap(),
        "草稿_仅群聊"
    );
    bob.client_mut().save_draft(&dm_ab, "").unwrap();
    assert_eq!(bob.client().get_draft(&dm_ab).unwrap(), "");
    assert_eq!(
        bob.client().get_draft(&bob_grp_conv).unwrap(),
        "草稿_仅群聊"
    );

    alice.close_client();
    bob.close_client();
    charlie.close_client();
    env.shutdown();
}

// =========================================================================
// T13｜无官方节点：三客户端纯自托管从零建单聊+建群+三方互发+单站故障离线补收+双站停报失败
// =========================================================================

#[test]
fn t13_zero_official_nodes_three_clients_dm_group_and_failover() {
    let mut env = DualRelayEnv::start_default();
    let transport = env.build_http_transport();

    let mut alice = env.create_user("Alice", transport.clone(), "t13_grp");
    let mut bob = env.create_user("Bob", transport.clone(), "t13_grp");
    let mut charlie = env.create_user("Charlie", transport.clone(), "t13_grp");

    // 确认三端均无任何默认推荐节点
    for u in [&mut alice, &mut bob, &mut charlie] {
        assert_eq!(
            u.client_mut().clear_default_recommended_relays().unwrap(),
            0
        );
        let relays = u.client().list_relays().unwrap();
        assert_eq!(relays.len(), 2);
        assert!(
            relays
                .iter()
                .all(|r| !r.is_default_recommended && r.base_url.starts_with("https://"))
        );
    }

    // 1. 纯自托管 HTTPS 完成 A/B 单聊 + A/C 加友
    let dm_ab = env.make_verified_friends(&mut alice, &mut bob);
    let _dm_ac = env.make_verified_friends(&mut alice, &mut charlie);

    let dm_msg = alice
        .client_mut()
        .send_text_message(&dm_ab, "T13_PURE_SELFHOST_DM", false)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    assert_eq!(
        alice
            .client()
            .get_message_view(&dm_msg.message_id)
            .unwrap()
            .unwrap()
            .delivery_state,
        MessageDeliveryState::DeviceDelivered
    );

    // 2. 纯自托管建群并完成三方互发
    let grp = alice
        .client_mut()
        .create_group(
            "T13无官方节点群",
            &[bob.identity_id.clone(), charlie.identity_id.clone()],
        )
        .unwrap();
    let group_id = grp.group_id.clone();
    let grp_conv_id = grp.conversation_id.clone();

    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut bob, &mut []);
    accept_pending_group_invite_and_converge(&group_id, &mut alice, &mut charlie, &mut [&mut bob]);

    let bob_grp_conv = bob.group_conv_id(&group_id);
    let charlie_grp_conv = charlie.group_conv_id(&group_id);

    alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T13_FROM_ALICE", true)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();

    bob.client_mut()
        .send_text_message(&bob_grp_conv, "T13_FROM_BOB", true)
        .unwrap();
    bob.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    charlie.client_mut().sync_now().unwrap();

    charlie
        .client_mut()
        .send_text_message(&charlie_grp_conv, "T13_FROM_CHARLIE", true)
        .unwrap();
    charlie.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();

    for u in [&alice, &bob, &charlie] {
        let local_conv = u.group_conv_id(&group_id);
        let texts: Vec<String> = u
            .client()
            .get_messages(&local_conv, None, 50)
            .unwrap()
            .items
            .into_iter()
            .filter(|m| !m.is_system)
            .map(|m| m.body)
            .collect();
        assert!(texts.contains(&"T13_FROM_ALICE".to_string()));
        assert!(texts.contains(&"T13_FROM_BOB".to_string()));
        assert!(texts.contains(&"T13_FROM_CHARLIE".to_string()));
    }

    // 3. 停掉 N1（仅留 N2 有副本），离线成员 C 回线仍能从 N2 补收
    charlie.client_mut().set_offline_mode(true);
    env.stop_n1();
    let fail_over_msg = alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T13_RECOVER_VIA_N2_ONLY", true)
        .unwrap();
    alice.client_mut().sync_now().unwrap();
    bob.client_mut().sync_now().unwrap();
    charlie.client_mut().set_offline_mode(false);
    charlie.client_mut().sync_now().unwrap();
    alice.client_mut().sync_now().unwrap();

    assert!(
        charlie
            .client()
            .get_messages(&charlie_grp_conv, None, 50)
            .unwrap()
            .items
            .iter()
            .any(|m| m.body == "T13_RECOVER_VIA_N2_ONLY")
    );
    assert_eq!(
        alice
            .client()
            .get_message_view(&fail_over_msg.message_id)
            .unwrap()
            .unwrap()
            .delivery_label,
        "2/2 台成员设备已收到"
    );

    // 4. 两站皆停：绝不假报成功
    env.stop_n2();
    let dead_msg = alice
        .client_mut()
        .send_text_message(&grp_conv_id, "T13_ALL_RELAYS_DOWN", true)
        .unwrap();
    let dead_rep = alice.client_mut().sync_now().unwrap();
    assert_eq!(dead_rep.outbox_accepted, 0);
    assert!(!dead_rep.relay_errors.is_empty());
    let mv_dead = alice
        .client()
        .get_message_view(&dead_msg.message_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        mv_dead.delivery_state,
        MessageDeliveryState::RetryableFailure
    );
    assert_ne!(mv_dead.delivery_state, MessageDeliveryState::RelayAccepted);

    alice.close_client();
    bob.close_client();
    charlie.close_client();
    env.shutdown();
}
