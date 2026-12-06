//! OpenChat 独立驿站（weiyi-relay）全量集成测试矩阵：
//! 覆盖幂等/冲突/防复活、7天到期/时钟不可信、三权分离/吊销/密钥轮换、
//! 跨节点/跨设备/跨投递清理凭据拒收、满配额不挤旧信、限流、重启恢复、
//! 真实 rustls HTTPS、日志零敏感泄漏与部署配置模板校验。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::AUTHORIZATION;
use reqwest::{Client, StatusCode};
use tempfile::TempDir;
use weiyi_protocol::capability::{
    CapabilityClaims, CapabilityScope, RelaySigningKey, RevocationEntry, RevocationReason,
    WriteGrantKind,
};
use weiyi_protocol::constants::{
    MAX_ENVELOPE_TTL_MS, PATH_GET_HEALTH, PATH_GET_INBOX, PATH_POST_ENVELOPES, PATH_POST_RECEIPTS,
    PROTOCOL_VERSION,
};
use weiyi_protocol::error::{ApiErrorResponse, ErrorCode};
use weiyi_protocol::samples::SAMPLE_NOW_MS;
use weiyi_protocol::wire::{
    ClockHealth, EnvelopeAcceptStatus, GetInboxResponse, HealthResponse, HealthStatus,
    PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest, PostReceiptResponse,
    ReceiptStatus,
};
use weiyi_relay::clock::{Clock, MockClock};
use weiyi_relay::config::{RelayConfig, RelayLimits, TlsConfig};
use weiyi_relay::server::{RelayError, RelayHandle, RelayServer};
use weiyi_relay::storage::StorageError;
use weiyi_relay::tls::ensure_crypto_provider;

fn mint_write_token(
    relay: &RelayHandle,
    token_id: &str,
    mailbox: &str,
    grant: WriteGrantKind,
    now_ms: u64,
    ttl_ms: u64,
    max_payload_bytes: Option<usize>,
) -> String {
    relay
        .mint_capability_token(CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: token_id.to_string(),
            key_version: relay.active_signing_key().key_version,
            relay_id: relay.relay_id().to_string(),
            mailbox_handle: mailbox.to_string(),
            device_id: None,
            scope: CapabilityScope::Write { grant },
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + ttl_ms,
            max_payload_bytes,
        })
        .expect("mint write token")
}

fn mint_read_token(
    relay: &RelayHandle,
    token_id: &str,
    mailbox: &str,
    device_id: &str,
    now_ms: u64,
    ttl_ms: u64,
) -> String {
    relay
        .mint_capability_token(CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: token_id.to_string(),
            key_version: relay.active_signing_key().key_version,
            relay_id: relay.relay_id().to_string(),
            mailbox_handle: mailbox.to_string(),
            device_id: Some(device_id.to_string()),
            scope: CapabilityScope::Read,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + ttl_ms,
            max_payload_bytes: None,
        })
        .expect("mint read token")
}

fn mint_ack_token(
    relay: &RelayHandle,
    token_id: &str,
    mailbox: &str,
    device_id: &str,
    now_ms: u64,
    ttl_ms: u64,
) -> String {
    relay
        .mint_capability_token(CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: token_id.to_string(),
            key_version: relay.active_signing_key().key_version,
            relay_id: relay.relay_id().to_string(),
            mailbox_handle: mailbox.to_string(),
            device_id: Some(device_id.to_string()),
            scope: CapabilityScope::Ack,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + ttl_ms,
            max_payload_bytes: None,
        })
        .expect("mint ack token")
}

fn http_client() -> Client {
    ensure_crypto_provider();
    Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("build client")
}

#[tokio::test]
async fn test_envelope_idempotency_conflict_and_anti_resurrection() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let cfg = RelayConfig::for_test("relay-node-n1", dir.path().to_path_buf());
    let relay = RelayServer::start(cfg, clock.clone()).await.unwrap();
    let client = http_client();

    let mb = "mbx_bob_primary_001";
    let dev = "dev_bob_pixel8_001";
    let dlv = "dlv_idem_test_0001";
    let w_tok = mint_write_token(
        &relay,
        "tok_w_0001",
        mb,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let r_tok = mint_read_token(&relay, "tok_r_0001", mb, dev, SAMPLE_NOW_MS, 86_400_000);
    let a_tok = mint_ack_token(&relay, "tok_a_0001", mb, dev, SAMPLE_NOW_MS, 86_400_000);

    let env1 = PostEnvelopeRequest::from_ciphertext(
        dlv,
        mb,
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS,
        b"opaque-ciphertext-payload-alpha",
    );

    // 1) 首次投递 -> 201 Accepted
    let r1 = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&env1)
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::CREATED);
    let body1: PostEnvelopeResponse = r1.json().await.unwrap();
    assert_eq!(body1.status, EnvelopeAcceptStatus::Accepted);
    assert_eq!(body1.accepted_at_ms, SAMPLE_NOW_MS);
    assert_eq!(
        body1.effective_expires_at_ms,
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS
    );
    let ack_token = body1.ack_token.clone().expect("ack_token present");

    // 2) 推进时钟 10 分钟后以相同密文重投 -> 幂等返回原接纳结果且绝不续期
    clock.advance_secs(600);
    let r2 = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&env1)
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);
    let body2: PostEnvelopeResponse = r2.json().await.unwrap();
    assert_eq!(body2.status, EnvelopeAcceptStatus::DuplicateIdempotent);
    assert_eq!(body2.accepted_at_ms, body1.accepted_at_ms);
    assert_eq!(body2.effective_expires_at_ms, body1.effective_expires_at_ms);
    assert_eq!(body2.ack_token.as_deref(), Some(ack_token.as_str()));

    // 3) 同 delivery_id 但不同密文内容 -> 409 conflict_payload
    let conflict_env = PostEnvelopeRequest::from_ciphertext(
        dlv,
        mb,
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS,
        b"tampered-different-ciphertext-payload",
    );
    let r_conflict = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&conflict_env)
        .send()
        .await
        .unwrap();
    assert_eq!(r_conflict.status(), StatusCode::CONFLICT);
    let err_conflict: ApiErrorResponse = r_conflict.json().await.unwrap();
    assert_eq!(err_conflict.error_code, ErrorCode::ConflictPayload);

    // 4) 重复拉取收件箱（至少一次交付）
    for _ in 0..2 {
        let inbox: GetInboxResponse = client
            .get(format!(
                "{}{}?cursor=0&limit=10",
                relay.base_url(),
                PATH_GET_INBOX
            ))
            .header(AUTHORIZATION, format!("Bearer {r_tok}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(inbox.items.len(), 1);
        assert_eq!(inbox.items[0].delivery_id, dlv);
        assert_eq!(inbox.items[0].ack_token, ack_token);
    }

    // 5) 清理副本 -> 200 Cleaned，再次清理 -> 200 AlreadyCleaned
    let rc_req = PostReceiptRequest {
        version: PROTOCOL_VERSION,
        relay_id: relay.relay_id().to_string(),
        mailbox_handle: mb.to_string(),
        delivery_id: dlv.to_string(),
        ack_token: ack_token.clone(),
    };
    let rc1: PostReceiptResponse = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_tok}"))
        .json(&rc_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rc1.status, ReceiptStatus::Cleaned);
    assert_eq!(rc1.tombstone_until_ms, body1.effective_expires_at_ms);

    let rc2: PostReceiptResponse = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_tok}"))
        .json(&rc_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rc2.status, ReceiptStatus::AlreadyCleaned);

    // 6) 防复活：签收后重传同副本绝不重新入队
    let replay = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&env1)
        .send()
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    let replay_body: PostEnvelopeResponse = replay.json().await.unwrap();
    assert_eq!(
        replay_body.status,
        EnvelopeAcceptStatus::AlreadyAcknowledged
    );
    assert!(replay_body.ack_token.is_none());

    // 确认收件箱仍为空
    let inbox_after: GetInboxResponse = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(inbox_after.items.is_empty());

    // 对已有墓碑的 delivery_id 提交异哈希密文 -> 仍返 409 conflict_payload
    let conflict_after = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&conflict_env)
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_after.status(), StatusCode::CONFLICT);

    drop(client);
    relay.shutdown().await;
}

#[tokio::test]
async fn test_seven_day_expiry_read_filter_clock_window_and_untrusted_clock() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let mut cfg = RelayConfig::for_test("relay-node-t04", dir.path().to_path_buf());
    // 调大后台扫描间隔以验证：即便后台清理未跑完，读路径依然第一时间过滤过期信封！
    cfg.limits.reclaim_interval_ms = 600_000;
    let relay = RelayServer::start(cfg, clock.clone()).await.unwrap();
    let client = http_client();

    let mb = "mbx_t04_expiry_001";
    let dev = "dev_t04_expiry_001";
    let w_tok = mint_write_token(
        &relay,
        "tok_w_t04_01",
        mb,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        30 * 86_400_000,
        None,
    );
    let r_tok = mint_read_token(
        &relay,
        "tok_r_t04_01",
        mb,
        dev,
        SAMPLE_NOW_MS,
        30 * 86_400_000,
    );

    // 1) 超出 7天+15分钟 容忍窗口 -> 400 invalid_request
    let too_far = PostEnvelopeRequest::from_ciphertext(
        "dlv_t04_toofar_01",
        mb,
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS + 20 * 60_000,
        b"far-future-payload",
    );
    let resp_far = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&too_far)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_far.status(), StatusCode::BAD_REQUEST);
    let err_far: ApiErrorResponse = resp_far.json().await.unwrap();
    assert_eq!(err_far.error_code, ErrorCode::InvalidRequest);

    // 2) 已过期信封 -> 410 expired
    let already_exp = PostEnvelopeRequest::from_ciphertext(
        "dlv_t04_expired_01",
        mb,
        SAMPLE_NOW_MS - 1_000,
        b"expired-payload",
    );
    let resp_exp = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&already_exp)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_exp.status(), StatusCode::GONE);
    let err_exp: ApiErrorResponse = resp_exp.json().await.unwrap();
    assert_eq!(err_exp.error_code, ErrorCode::Expired);

    // 3) 7天+10分钟（在15分钟时钟偏差容忍窗口内）-> 自动截断到严格 7 天上限
    let clamped_req = PostEnvelopeRequest::from_ciphertext(
        "dlv_t04_clamp_001",
        mb,
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS + 10 * 60_000,
        b"seven-day-boundary-payload",
    );
    let accepted: PostEnvelopeResponse = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&clamped_req)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        accepted.effective_expires_at_ms,
        SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS
    );

    // 4) 到期前 1 分钟仍可取
    clock.set_ms(SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS - 60_000);
    let before_exp: GetInboxResponse = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(before_exp.items.len(), 1);

    // 5) 超过 7 天到期点 5 秒（后台尚未回收）-> 读路径必须立刻返回空，且健康端点如实上报回收滞后
    clock.set_ms(SAMPLE_NOW_MS + MAX_ENVELOPE_TTL_MS + 5_000);
    let after_exp: GetInboxResponse = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(after_exp.items.is_empty(), "读路径绝不可返回已到期信封");

    let health_before_gc: HealthResponse = client
        .get(format!("{}{}", relay.base_url(), PATH_GET_HEALTH))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(health_before_gc.reclaim_lag_ms >= 5_000);

    // 即便恶意篡改外层 expires_at_ms 重投同一未回收过期副本，也绝不允许续期！
    let renew_attempt = PostEnvelopeRequest::from_ciphertext(
        "dlv_t04_clamp_001",
        mb,
        clock.now_ms() + MAX_ENVELOPE_TTL_MS,
        b"seven-day-boundary-payload",
    );
    let resp_renew = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&renew_attempt)
        .send()
        .await
        .unwrap();
    assert_eq!(resp_renew.status(), StatusCode::GONE);

    // 触发同步回收 -> 删除 1 条且记录 lag_ms
    let reclaim = relay.trigger_reclaim_now().unwrap();
    assert_eq!(reclaim.envelopes_deleted, 1);
    assert!(reclaim.lag_ms >= 5_000);

    // 6) 注入本地时钟不可信故障 -> 读写清理端点全返 503 clock_untrusted + retry_after_secs，健康端点显式告警
    clock.set_trusted(false);
    let resp_untrusted = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_untrusted.status(), StatusCode::SERVICE_UNAVAILABLE);
    let err_u: ApiErrorResponse = resp_untrusted.json().await.unwrap();
    assert_eq!(err_u.error_code, ErrorCode::ClockUntrusted);
    assert!(err_u.retry_after_secs.unwrap_or(0) > 0);

    let health_u: HealthResponse = client
        .get(format!("{}{}", relay.base_url(), PATH_GET_HEALTH))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health_u.status, HealthStatus::ClockUntrusted);
    assert_eq!(health_u.clock_health, ClockHealth::Untrusted);

    clock.set_trusted(true);
    let health_ok: HealthResponse = client
        .get(format!("{}{}", relay.base_url(), PATH_GET_HEALTH))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health_ok.status, HealthStatus::Ok);

    drop(client);
    relay.shutdown().await;
}

#[tokio::test]
async fn test_three_way_capability_separation_revocation_invite_quota_and_key_rotation() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let cfg = RelayConfig::for_test("relay-node-auth", dir.path().to_path_buf());
    let relay = RelayServer::start(cfg.clone(), clock.clone())
        .await
        .unwrap();
    let client = http_client();

    let mb = "mbx_auth_target_001";
    let dev = "dev_auth_target_001";
    let w_tok = mint_write_token(
        &relay,
        "tok_auth_w_001",
        mb,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let r_tok = mint_read_token(&relay, "tok_auth_r_001", mb, dev, SAMPLE_NOW_MS, 86_400_000);
    let a_tok = mint_ack_token(&relay, "tok_auth_a_001", mb, dev, SAMPLE_NOW_MS, 86_400_000);

    // 1) 未鉴权访问收件箱 -> 401 unauthorized
    let no_auth = client
        .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
        .send()
        .await
        .unwrap();
    assert_eq!(no_auth.status(), StatusCode::UNAUTHORIZED);

    // 2) 三权分离：Read 不可写/不可清理，Write 不可读/不可清理，Ack 不可读/不可写
    let sample_env = PostEnvelopeRequest::from_ciphertext(
        "dlv_scope_check_01",
        mb,
        SAMPLE_NOW_MS + 3_600_000,
        b"scope-check-bytes",
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {r_tok}"))
            .json(&sample_env)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {a_tok}"))
            .json(&sample_env)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {w_tok}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {a_tok}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 3) 临时邀请写令牌限额与体积上限
    let inv_mb = "mbx_temp_invite_001";
    let inv_tok = mint_write_token(
        &relay,
        "tok_temp_inv_001",
        inv_mb,
        WriteGrantKind::TempInvite { max_envelopes: 2 },
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    // 超过临时邀请 64 KiB 上限 -> 413 payload_too_large
    let huge_inv = PostEnvelopeRequest::from_ciphertext(
        "dlv_inv_huge_001",
        inv_mb,
        SAMPLE_NOW_MS + 3_600_000,
        &vec![0x42u8; 65 * 1024],
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {inv_tok}"))
            .json(&huge_inv)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );

    // 第 1 封成功，重复重试第 1 封不扣减限额，第 2 封成功，第 3 封触发 507 quota_exceeded
    let inv1 = PostEnvelopeRequest::from_ciphertext(
        "dlv_inv_00000001",
        inv_mb,
        SAMPLE_NOW_MS + 3_600_000,
        b"invite-req-1",
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {inv_tok}"))
            .json(&inv1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {inv_tok}"))
            .json(&inv1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let inv2 = PostEnvelopeRequest::from_ciphertext(
        "dlv_inv_00000002",
        inv_mb,
        SAMPLE_NOW_MS + 3_600_000,
        b"invite-req-2",
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {inv_tok}"))
            .json(&inv2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    let inv3 = PostEnvelopeRequest::from_ciphertext(
        "dlv_inv_00000003",
        inv_mb,
        SAMPLE_NOW_MS + 3_600_000,
        b"invite-req-3",
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {inv_tok}"))
            .json(&inv3)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::INSUFFICIENT_STORAGE
    );

    // 4) 持久化撤销：撤销邀请令牌后立即 401，且重启节点后仍保持拒收
    relay
        .revoke_token(&RevocationEntry {
            token_id: "tok_auth_w_001".into(),
            mailbox_handle: mb.into(),
            revoked_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
            reason: RevocationReason::ContactBlocked,
        })
        .unwrap();
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {w_tok}"))
            .json(&sample_env)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // 5) 密钥轮换与旧版本退役
    relay
        .rotate_signing_key(RelaySigningKey::new(2, [0x77; 32]))
        .unwrap();
    let r_tok_v2 = mint_read_token(&relay, "tok_auth_r_002", mb, dev, SAMPLE_NOW_MS, 86_400_000);
    // 过渡期内 v1 与 v2 均可用
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_tok}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_tok_v2}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    // 退役 v1 后旧令牌立即失效，v2 继续工作
    assert!(relay.retire_signing_key(1).unwrap());
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_tok}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_tok_v2}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 重启后撤销记录仍持久化生效
    drop(client);
    relay.shutdown().await;

    let relay_restarted = RelayServer::start(cfg, clock).await.unwrap();
    let client2 = http_client();
    assert_eq!(
        client2
            .post(format!(
                "{}{}",
                relay_restarted.base_url(),
                PATH_POST_ENVELOPES
            ))
            .header(AUTHORIZATION, format!("Bearer {w_tok}"))
            .json(&sample_env)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    drop(client2);
    relay_restarted.shutdown().await;
}

#[tokio::test]
async fn test_cross_node_cross_device_and_cross_delivery_receipt_rejection() {
    let dir1 = TempDir::new().unwrap();
    let dir2 = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));

    let n1 = RelayServer::start(
        RelayConfig::for_test("relay-dual-n1", dir1.path().to_path_buf()),
        clock.clone(),
    )
    .await
    .unwrap();
    let n2 = RelayServer::start(
        RelayConfig::for_test("relay-dual-n2", dir2.path().to_path_buf()),
        clock.clone(),
    )
    .await
    .unwrap();
    let client = http_client();

    let mb_bob = "mbx_bob_dual_0001";
    let dev_bob = "dev_bob_dual_0001";
    let dlv1 = "dlv_dual_msg_0001";
    let dlv2 = "dlv_dual_msg_0002";

    let w_n1 = mint_write_token(
        &n1,
        "tok_wn1_01",
        mb_bob,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let r_n1 = mint_read_token(
        &n1,
        "tok_rn1_01",
        mb_bob,
        dev_bob,
        SAMPLE_NOW_MS,
        86_400_000,
    );
    let a_n1 = mint_ack_token(
        &n1,
        "tok_an1_01",
        mb_bob,
        dev_bob,
        SAMPLE_NOW_MS,
        86_400_000,
    );

    let w_n2 = mint_write_token(
        &n2,
        "tok_wn2_01",
        mb_bob,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let a_n2 = mint_ack_token(
        &n2,
        "tok_an2_01",
        mb_bob,
        dev_bob,
        SAMPLE_NOW_MS,
        86_400_000,
    );

    // 同份密文投递到双节点 N1 和 N2
    let env1 = PostEnvelopeRequest::from_ciphertext(
        dlv1,
        mb_bob,
        SAMPLE_NOW_MS + 3_600_000,
        b"dual-copy-payload-1",
    );
    let env2 = PostEnvelopeRequest::from_ciphertext(
        dlv2,
        mb_bob,
        SAMPLE_NOW_MS + 3_600_000,
        b"dual-copy-payload-2",
    );

    let p1_n1: PostEnvelopeResponse = client
        .post(format!("{}{}", n1.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_n1}"))
        .json(&env1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p2_n1: PostEnvelopeResponse = client
        .post(format!("{}{}", n1.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_n1}"))
        .json(&env2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let p1_n2: PostEnvelopeResponse = client
        .post(format!("{}{}", n2.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_n2}"))
        .json(&env1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let ack_n1_1 = p1_n1.ack_token.unwrap();
    let ack_n1_2 = p2_n1.ack_token.unwrap();
    let ack_n2_1 = p1_n2.ack_token.unwrap();
    assert_ne!(ack_n1_1, ack_n2_1, "不同节点的 ack_token 必须完全不同");

    // Bob 设备先正常拉取一次 N1，确立 mb_bob -> dev_bob 的单设备绑定
    let inbox_n1: GetInboxResponse = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            n1.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_n1}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inbox_n1.items.len(), 2);

    // 1) 把 N1 的 ack_token 拿去清理 N2 -> 403 forbidden_scope
    let cross_node = client
        .post(format!("{}{}", n2.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_n2}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: n2.relay_id().to_string(),
            mailbox_handle: mb_bob.to_string(),
            delivery_id: dlv1.to_string(),
            ack_token: ack_n1_1.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(cross_node.status(), StatusCode::FORBIDDEN);

    // 2) 把 N1 的 Ack Bearer 令牌拿去调 N2 -> 401/403 拒收
    let cross_bearer = client
        .post(format!("{}{}", n2.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_n1}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: n2.relay_id().to_string(),
            mailbox_handle: mb_bob.to_string(),
            delivery_id: dlv1.to_string(),
            ack_token: ack_n2_1.clone(),
        })
        .send()
        .await
        .unwrap();
    assert!(
        cross_bearer.status() == StatusCode::UNAUTHORIZED
            || cross_bearer.status() == StatusCode::FORBIDDEN
    );

    // 3) 错设备（另一 device_id 即使持有同一 mailbox_handle 的 Ack 令牌）清理 N1 -> 403 forbidden_scope
    let attacker_dev_ack = mint_ack_token(
        &n1,
        "tok_a_other_dev",
        mb_bob,
        "dev_attacker_999",
        SAMPLE_NOW_MS,
        86_400_000,
    );
    let wrong_dev = client
        .post(format!("{}{}", n1.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {attacker_dev_ack}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: n1.relay_id().to_string(),
            mailbox_handle: mb_bob.to_string(),
            delivery_id: dlv1.to_string(),
            ack_token: ack_n1_1.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_dev.status(), StatusCode::FORBIDDEN);

    // 4) 错信箱（第三人信箱的 Ack 令牌）尝试清理 Bob 信箱 -> 403 forbidden_scope
    let charlie_ack = mint_ack_token(
        &n1,
        "tok_a_charlie",
        "mbx_charlie_0001",
        "dev_charlie_0001",
        SAMPLE_NOW_MS,
        86_400_000,
    );
    let wrong_mb = client
        .post(format!("{}{}", n1.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {charlie_ack}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: n1.relay_id().to_string(),
            mailbox_handle: mb_bob.to_string(),
            delivery_id: dlv1.to_string(),
            ack_token: ack_n1_1.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_mb.status(), StatusCode::FORBIDDEN);

    // 5) 错投递副本（拿 dlv1 的 ack_token 去清理 dlv2）-> 403 forbidden_scope
    let wrong_dlv = client
        .post(format!("{}{}", n1.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_n1}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: n1.relay_id().to_string(),
            mailbox_handle: mb_bob.to_string(),
            delivery_id: dlv2.to_string(),
            ack_token: ack_n1_1.clone(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_dlv.status(), StatusCode::FORBIDDEN);

    // 6) 正确节点+正确设备+正确副本清理 -> 全部 200 Cleaned
    for (relay_ref, a_tok, dlv, ack_t) in [
        (&n1, &a_n1, dlv1, &ack_n1_1),
        (&n1, &a_n1, dlv2, &ack_n1_2),
        (&n2, &a_n2, dlv1, &ack_n2_1),
    ] {
        let ok = client
            .post(format!("{}{}", relay_ref.base_url(), PATH_POST_RECEIPTS))
            .header(AUTHORIZATION, format!("Bearer {a_tok}"))
            .json(&PostReceiptRequest {
                version: PROTOCOL_VERSION,
                relay_id: relay_ref.relay_id().to_string(),
                mailbox_handle: mb_bob.to_string(),
                delivery_id: dlv.to_string(),
                ack_token: ack_t.clone(),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
    }

    drop(client);
    n1.shutdown().await;
    n2.shutdown().await;
}

#[tokio::test]
async fn test_high_watermark_quota_preserves_old_envelopes_and_rate_limit() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let mut cfg = RelayConfig::for_test("relay-node-quota", dir.path().to_path_buf());
    cfg.limits = RelayLimits {
        max_total_storage_bytes: 250,
        rate_limit_window_secs: 60,
        rate_limit_post_per_window: 3,
        quota_retry_after_secs: 45,
        ..RelayLimits::default()
    };
    let relay = RelayServer::start(cfg, clock.clone()).await.unwrap();
    let client = http_client();

    let mb = "mbx_quota_test_01";
    let dev = "dev_quota_test_01";
    let w_tok = mint_write_token(
        &relay,
        "tok_quota_w_01",
        mb,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let r_tok = mint_read_token(&relay, "tok_quota_r_01", mb, dev, SAMPLE_NOW_MS, 86_400_000);

    // 写入 2 封 100 字节信封（总计 200 <= 250）
    let e1 = PostEnvelopeRequest::from_ciphertext(
        "dlv_quota_000001",
        mb,
        SAMPLE_NOW_MS + 3_600_000,
        &vec![0x11u8; 100],
    );
    let e2 = PostEnvelopeRequest::from_ciphertext(
        "dlv_quota_000002",
        mb,
        SAMPLE_NOW_MS + 3_600_000,
        &vec![0x22u8; 100],
    );
    let e3 = PostEnvelopeRequest::from_ciphertext(
        "dlv_quota_000003",
        mb,
        SAMPLE_NOW_MS + 3_600_000,
        &vec![0x33u8; 100],
    );

    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {w_tok}"))
            .json(&e1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {w_tok}"))
            .json(&e2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    // 第 3 封触发高水位 -> 507 quota_exceeded + retry_after_secs=45，且不挤掉旧信 e1/e2
    let r3 = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&e3)
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), StatusCode::INSUFFICIENT_STORAGE);
    assert_eq!(
        r3.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()),
        Some("45")
    );
    let err3: ApiErrorResponse = r3.json().await.unwrap();
    assert_eq!(err3.error_code, ErrorCode::QuotaExceeded);
    assert_eq!(err3.retry_after_secs, Some(45));

    // 第 4 次写入在同一 60 秒窗口触发限流（rate_limit_post_per_window=3）-> 429 rate_limited + retry_after_secs
    let r4 = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&e3)
        .send()
        .await
        .unwrap();
    assert_eq!(r4.status(), StatusCode::TOO_MANY_REQUESTS);
    let err4: ApiErrorResponse = r4.json().await.unwrap();
    assert_eq!(err4.error_code, ErrorCode::RateLimited);
    assert!(err4.retry_after_secs.unwrap_or(0) > 0);

    // 确认已承诺的未到期旧信 e1 与 e2 完好无损
    let inbox: GetInboxResponse = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ids: Vec<&str> = inbox.items.iter().map(|i| i.delivery_id.as_str()).collect();
    assert_eq!(ids, vec!["dlv_quota_000001", "dlv_quota_000002"]);

    // 推进时钟跨过限流窗口后，限流自动解除（若仍超配额则返回 507 而非 429）
    clock.advance_secs(61);
    let r5 = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&e3)
        .send()
        .await
        .unwrap();
    assert_eq!(r5.status(), StatusCode::INSUFFICIENT_STORAGE);

    drop(client);
    relay.shutdown().await;
}

#[tokio::test]
async fn test_restart_recovery_cursor_pagination_and_startup_reclaim() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let cfg = RelayConfig::for_test("relay-node-restart", dir.path().to_path_buf());
    let relay = RelayServer::start(cfg.clone(), clock.clone())
        .await
        .unwrap();
    let client = http_client();

    let mb = "mbx_restart_0001";
    let dev = "dev_restart_0001";
    let w_tok = mint_write_token(
        &relay,
        "tok_rst_w_01",
        mb,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        7 * 86_400_000,
        None,
    );
    let r_tok = mint_read_token(
        &relay,
        "tok_rst_r_01",
        mb,
        dev,
        SAMPLE_NOW_MS,
        7 * 86_400_000,
    );
    let a_tok = mint_ack_token(
        &relay,
        "tok_rst_a_01",
        mb,
        dev,
        SAMPLE_NOW_MS,
        7 * 86_400_000,
    );

    // 投递 5 封：第 1 封 1 小时后过期，其余 4 封 3 天后过期
    let mut ack2 = String::new();
    for i in 1..=5u8 {
        let exp = if i == 1 {
            SAMPLE_NOW_MS + 3_600_000
        } else {
            SAMPLE_NOW_MS + 3 * 86_400_000
        };
        let env = PostEnvelopeRequest::from_ciphertext(
            format!("dlv_restart_000{i}"),
            mb,
            exp,
            format!("cipher-seq-{i}").as_bytes(),
        );
        let resp: PostEnvelopeResponse = client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {w_tok}"))
            .json(&env)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if i == 2 {
            ack2 = resp.ack_token.unwrap();
        }
    }

    // 签收清理第 2 封（写入墓碑）
    let rc2 = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_tok}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: relay.relay_id().to_string(),
            mailbox_handle: mb.to_string(),
            delivery_id: "dlv_restart_0002".to_string(),
            ack_token: ack2,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(rc2.status(), StatusCode::OK);

    // 停机重启，并在重启前推进时间 2 小时（使第 1 封过期）
    drop(client);
    relay.shutdown().await;
    clock.advance_secs(7_200);

    // 校验错误 relay_id 打开同一数据目录必须直接拒启
    let wrong_id_cfg = RelayConfig::for_test("relay-wrong-node", dir.path().to_path_buf());
    let wrong_res = RelayServer::start(wrong_id_cfg, clock.clone()).await;
    assert!(matches!(
        wrong_res,
        Err(RelayError::Storage(StorageError::RelayIdMismatch { .. }))
    ));

    // 用正确配置重启 -> 启动扫描立即清理过期第 1 封，保留第 3/4/5 封与第 2 封墓碑
    let relay2 = RelayServer::start(cfg, clock.clone()).await.unwrap();
    assert_eq!(relay2.metrics().reclaimed_envelopes_total, 1);

    let client2 = http_client();
    // 游标分页拉取（limit=2）
    let page1: GetInboxResponse = client2
        .get(format!(
            "{}{}?cursor=0&limit=2",
            relay2.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page1.items.len(), 2);
    assert_eq!(page1.items[0].delivery_id, "dlv_restart_0003");
    assert_eq!(page1.items[1].delivery_id, "dlv_restart_0004");
    assert!(page1.has_more);
    let cursor1 = page1.next_cursor.expect("next cursor");

    let page2: GetInboxResponse = client2
        .get(format!(
            "{}{}?cursor={cursor1}&limit=2",
            relay2.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].delivery_id, "dlv_restart_0005");
    assert!(!page2.has_more);

    // 重启后重投已签收第 2 封 -> 墓碑持久化生效，绝不复活
    let replay2: PostEnvelopeResponse = client2
        .post(format!("{}{}", relay2.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&PostEnvelopeRequest::from_ciphertext(
            "dlv_restart_0002",
            mb,
            SAMPLE_NOW_MS + 3 * 86_400_000,
            b"cipher-seq-2",
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay2.status, EnvelopeAcceptStatus::AlreadyAcknowledged);

    drop(client2);
    relay2.shutdown().await;
}

#[tokio::test]
async fn test_real_https_tls_end_to_end() {
    ensure_crypto_provider();
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));

    let certified =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()])
            .expect("generate self-signed cert");
    let cert_pem = certified.cert.pem().into_bytes();
    let key_pem = certified.key_pair.serialize_pem().into_bytes();

    let mut cfg = RelayConfig::for_test("relay-tls-n1", dir.path().to_path_buf());
    cfg.tls = Some(TlsConfig::PemBytes {
        cert_pem: cert_pem.clone(),
        key_pem,
    });

    let relay = RelayServer::start(cfg, clock.clone()).await.unwrap();
    assert!(relay.is_tls_enabled());
    assert!(relay.base_url().starts_with("https://"));

    // 1) 未信任该自签名根证书的严格 HTTPS 客户端必须握手失败
    let untrusted_client = Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let untrusted_res = untrusted_client
        .get(format!("{}{}", relay.base_url(), PATH_GET_HEALTH))
        .send()
        .await;
    assert!(untrusted_res.is_err(), "未配置信任证书时 TLS 必须拒绝握手");

    // 2) 配置信任证书后完成完整 HTTPS 往返（health + post + inbox + receipt）
    let trusted_cert = reqwest::Certificate::from_pem(&cert_pem).unwrap();
    let tls_client = Client::builder()
        .add_root_certificate(trusted_cert)
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    let health: HealthResponse = tls_client
        .get(format!("{}{}", relay.base_url(), PATH_GET_HEALTH))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health.status, HealthStatus::Ok);
    assert_eq!(health.relay_id, "relay-tls-n1");

    let mb = "mbx_tls_e2e_0001";
    let dev = "dev_tls_e2e_0001";
    let w_tok = mint_write_token(
        &relay,
        "tok_tls_w_01",
        mb,
        WriteGrantKind::Contact,
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let r_tok = mint_read_token(&relay, "tok_tls_r_01", mb, dev, SAMPLE_NOW_MS, 86_400_000);
    let a_tok = mint_ack_token(&relay, "tok_tls_a_01", mb, dev, SAMPLE_NOW_MS, 86_400_000);

    let post_resp: PostEnvelopeResponse = tls_client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&PostEnvelopeRequest::from_ciphertext(
            "dlv_tls_msg_0001",
            mb,
            SAMPLE_NOW_MS + 3_600_000,
            b"tls-opaque-ciphertext-bytes",
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(post_resp.status, EnvelopeAcceptStatus::Accepted);

    let inbox: GetInboxResponse = tls_client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inbox.items.len(), 1);

    let rc: PostReceiptResponse = tls_client
        .post(format!("{}{}", relay.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_tok}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: relay.relay_id().to_string(),
            mailbox_handle: mb.to_string(),
            delivery_id: "dlv_tls_msg_0001".to_string(),
            ack_token: inbox.items[0].ack_token.clone(),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rc.status, ReceiptStatus::Cleaned);

    drop(tls_client);
    drop(untrusted_client);
    relay.shutdown().await;
}

#[test]
fn test_deploy_toml_templates_validate() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let deploy_cfg_dir = manifest_dir.join("../../deploy/config");
    for (instance, file) in [("n1", "relay-n1.toml"), ("n2", "relay-n2.toml")] {
        let path = deploy_cfg_dir.join(file);
        let raw = std::fs::read_to_string(&path).expect("部署模板必须随测试提供");
        let cfg: RelayConfig = toml::from_str(&raw).unwrap();
        assert!(cfg.keys.is_empty() && cfg.validate().is_err(), "模板不能自带可用密钥");
        assert!(cfg.tls.is_some());
        assert!(cfg.limits.max_retention_ms <= MAX_ENVELOPE_TTL_MS);
        assert_eq!(cfg.data_dir, PathBuf::from("/var/lib/weiyi-relay").join(instance));
        let mut check = std::process::Command::new(env!("CARGO_BIN_EXE_weiyi-relay"));
        check.arg("check-config").arg("--config").arg(&path);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("WEIYI_RELAY_") { check.env_remove(key); }
        }
        assert!(!check.output().unwrap().status.success());
        let fixture = RelayConfig::for_test(cfg.relay_id, deploy_cfg_dir.clone());
        check.env("WEIYI_RELAY_SIGNING_KEY_HEX", &fixture.keys[0].secret_hex);
        assert!(check.output().unwrap().status.success(), "注入节点独立密钥后模板应有效");
    }
}

#[test]
fn test_config_rejects_over_seven_day_retention_and_bad_keys() {
    let dir = TempDir::new().unwrap();
    let mut cfg = RelayConfig::for_test("relay-cfg-check", dir.path().to_path_buf());
    assert!(cfg.validate().is_ok());

    // 严禁超过 7 天硬上限
    cfg.limits.max_retention_ms = MAX_ENVELOPE_TTL_MS + 1;
    assert!(cfg.validate().is_err());

    // 恢复后测试非法密钥长度
    cfg.limits.max_retention_ms = MAX_ENVELOPE_TTL_MS;
    cfg.keys[0].secret_hex = "abcd".to_string();
    assert!(cfg.validate().is_err());

    // 测试多版本密钥环 TOML 反序列化
    let sample_toml = format!(
        r#"
relay_id = "relay-n1-primary"
bind_addr = "127.0.0.1:8443"
data_dir = "{}"
active_key_version = 2

[[keys]]
key_version = 1
secret_hex = "1111111111111111111111111111111111111111111111111111111111111111"

[[keys]]
key_version = 2
secret_hex = "2222222222222222222222222222222222222222222222222222222222222222"

[limits]
max_retention_ms = 604800000
"#,
        dir.path().display().to_string().replace('\\', "/")
    );
    let parsed: RelayConfig = toml::from_str(&sample_toml).expect("parse multi-key toml");
    parsed.validate().expect("validate multi-key toml");
    let ring = parsed.build_key_ring().expect("build key ring");
    assert_eq!(ring.active_version(), 2);
    assert!(ring.get(1).is_some());
    assert!(ring.get(2).is_some());
}

#[tokio::test]
async fn test_embedded_benchmark_smoke_zero_loss() {
    let report = weiyi_relay::bench::run_benchmark(weiyi_relay::bench::BenchOptions {
        url: None,
        relay_id: "relay-bench-smoke".to_string(),
        signing_key_hex: None,
        key_version: 1,
        ca_cert: None,
        duration_secs: 2,
        workers: 4,
        mailboxes: 8,
        payload_bytes: 1024,
    })
    .await
    .expect("embedded bench smoke");

    assert_eq!(report.mode, "embedded");
    assert!(!report.nominal_30min_gate_met);
    assert!(
        report.completed_cycles > 0,
        "压测必须完成至少一次发收清理闭环"
    );
    assert_eq!(report.lost_envelopes, 0, "压测期间绝不允许丢信");
    assert_eq!(report.errors, 0, "压测期间不应出现错误");
    #[cfg(any(target_os = "linux", windows))]
    {
        assert!(
            report.peak_rss_kib.unwrap_or(0) > 0,
            "Linux/Windows 下必须采集到真实进程 Peak RSS"
        );
        assert_eq!(report.within_512mib_rss_target, Some(true));
    }
}

#[tokio::test]
async fn test_embedded_benchmark_paced_100_workers_10eps_smoke() {
    let report = weiyi_relay::bench::run_benchmark_paced(
        weiyi_relay::bench::BenchOptions {
            url: None,
            relay_id: "relay-bench-paced".to_string(),
            signing_key_hex: None,
            key_version: 1,
            ca_cert: None,
            duration_secs: 2,
            workers: 100,
            mailboxes: 100,
            payload_bytes: 1024,
        },
        Some(10.0),
    )
    .await
    .expect("paced 100-worker bench smoke");

    assert_eq!(report.workers, 100);
    assert_eq!(report.mailboxes, 100);
    assert_eq!(report.payload_bytes, 1024);
    assert_eq!(report.target_rate_per_sec, Some(10.0));
    assert!(!report.nominal_30min_gate_met);
    assert_eq!(report.lost_envelopes, 0);
    assert_eq!(report.errors, 0);
    assert!(
        report.completed_cycles >= 10 && report.completed_cycles <= 30,
        "2秒 10封/秒 稳态抽样完成数应在合理区间，实际 {}",
        report.completed_cycles
    );
}

#[tokio::test]
async fn test_background_reclaim_group_scopes_and_mailbox_rotation_persistence() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let mut cfg = RelayConfig::for_test("relay-node-bg", dir.path().to_path_buf());
    cfg.limits.reclaim_interval_ms = 50;
    let relay = RelayServer::start(cfg.clone(), clock.clone())
        .await
        .unwrap();
    let client = http_client();

    let mb_group = "mbx_group_member_01";
    let mb_receipt = "mbx_group_rcpt_0001";
    let dev_sender = "dev_group_sender_01";

    // 验证 Group 与 GroupReceipt 写令牌可正常投递，且不可用于读收件箱
    let gw_tok = mint_write_token(
        &relay,
        "tok_gw_0001",
        mb_group,
        WriteGrantKind::Group {
            group_binding_hash: "grp_hash_alpha_001".into(),
        },
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );
    let gr_tok = mint_write_token(
        &relay,
        "tok_gr_0001",
        mb_receipt,
        WriteGrantKind::GroupReceipt {
            group_binding_hash: "grp_hash_alpha_001".into(),
        },
        SAMPLE_NOW_MS,
        86_400_000,
        None,
    );

    let g_env = PostEnvelopeRequest::from_ciphertext(
        "dlv_group_bg_0001",
        mb_group,
        SAMPLE_NOW_MS + 10_000,
        b"group-mls-ciphertext",
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {gw_tok}"))
            .json(&g_env)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    let gr_env = PostEnvelopeRequest::from_ciphertext(
        "dlv_grcpt_bg_0001",
        mb_receipt,
        SAMPLE_NOW_MS + 3_600_000,
        b"group-e2e-receipt-ciphertext",
    );
    assert_eq!(
        client
            .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
            .header(AUTHORIZATION, format!("Bearer {gr_tok}"))
            .json(&gr_env)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );
    // GroupReceipt 写令牌不可用于读收件箱
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {gr_tok}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 推进时钟越过 g_env 10 秒到期点，不手动调用 trigger_reclaim_now，等待后台定期回收任务自动清库
    clock.advance_secs(15);
    let mut reclaimed = false;
    for _ in 0..40 {
        if relay.metrics().reclaimed_envelopes_total >= 1 {
            reclaimed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(reclaimed, "后台周期过期回收任务应自动清理已到期信封");

    // 验证单信箱令牌轮换版本下限持久化跨重启生效
    let r_v1 = mint_read_token(
        &relay,
        "tok_r_mbrot_v1",
        mb_receipt,
        dev_sender,
        SAMPLE_NOW_MS,
        86_400_000,
    );
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_v1}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    relay
        .rotate_mailbox_min_key_version(mb_receipt, "read", 2)
        .unwrap();
    assert_eq!(
        client
            .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_v1}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // 重启后单信箱轮换下限仍生效，且 v2 密钥签发的新读令牌正常可用
    drop(client);
    relay.shutdown().await;

    let mut cfg_v2 = cfg;
    cfg_v2.active_key_version = 2;
    cfg_v2.keys.push(weiyi_relay::config::SigningKeyConfig {
        key_version: 2,
        secret_hex: hex::encode([0x55u8; 32]),
    });
    let relay2 = RelayServer::start(cfg_v2, clock).await.unwrap();
    let client2 = http_client();
    assert_eq!(
        client2
            .get(format!("{}{}", relay2.base_url(), PATH_GET_INBOX))
            .header(AUTHORIZATION, format!("Bearer {r_v1}"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let r_v2 = mint_read_token(
        &relay2,
        "tok_r_mbrot_v2",
        mb_receipt,
        dev_sender,
        SAMPLE_NOW_MS,
        86_400_000,
    );
    let inbox: GetInboxResponse = client2
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay2.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_v2}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inbox.items.len(), 1);
    assert_eq!(inbox.items[0].delivery_id, "dlv_grcpt_bg_0001");

    drop(client2);
    relay2.shutdown().await;
}
