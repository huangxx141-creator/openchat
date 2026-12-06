//! 独立进程级日志脱敏、外层拒收未知字段与 SQLite 签收擦除验收测试。
//!
//! 独立成单独集成测试目标以便安装与生产一致的全局 `tracing` 订阅器（覆盖全部 Tokio 工作线程与阻塞池），
//! 硬断言实际捕获到全部 4 个端点的 `relay_request` 日志且零敏感内容泄漏。

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::header::AUTHORIZATION;
use reqwest::{Client, StatusCode};
use tempfile::TempDir;
use tracing_subscriber::fmt::MakeWriter;
use weiyi_protocol::capability::{CapabilityClaims, CapabilityScope, WriteGrantKind};
use weiyi_protocol::constants::{
    PATH_GET_HEALTH, PATH_GET_INBOX, PATH_POST_ENVELOPES, PATH_POST_RECEIPTS, PROTOCOL_VERSION,
};
use weiyi_protocol::samples::SAMPLE_NOW_MS;
use weiyi_protocol::wire::{PostEnvelopeRequest, PostEnvelopeResponse, PostReceiptRequest};
use weiyi_relay::clock::MockClock;
use weiyi_relay::config::RelayConfig;
use weiyi_relay::server::{RelayHandle, RelayServer};
use weiyi_relay::tls::ensure_crypto_provider;

#[derive(Clone, Default)]
struct BufLogWriter {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl Write for BufLogWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for BufLogWriter {
    type Writer = BufLogWriter;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn mint(relay: &RelayHandle, claims: CapabilityClaims) -> String {
    relay.mint_capability_token(claims).expect("mint token")
}

#[tokio::test]
async fn test_global_sanitized_logs_and_disk_wipe_zero_leak() {
    ensure_crypto_provider();
    let log_writer = BufLogWriter::default();
    // 捕获驿站自身（含 DEBUG）、axum 与 hyper 服务端全部日志；排除同进程测试客户端 reqwest/hyper_util::client 的外发连接日志
    let filter = tracing_subscriber::EnvFilter::new(
        "weiyi_relay=debug,axum=debug,hyper_util::server=debug,warn",
    );
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(log_writer.clone())
        .with_ansi(false)
        .json()
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("install global tracing subscriber");

    let dir = TempDir::new().unwrap();
    let clock = Arc::new(MockClock::new(SAMPLE_NOW_MS));
    let cfg = RelayConfig::for_test("relay-privacy-n1", dir.path().to_path_buf());
    let relay = RelayServer::start(cfg, clock.clone()).await.unwrap();
    let db_path = relay.db_path().to_path_buf();
    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    let canary_payload = b"WEIYI_CANARY_CIPHERTEXT_SECRET_99182";
    let canary_b64 = STANDARD.encode(canary_payload);
    let canary_mb = "mbx_canary_secret_handle_77";
    let canary_dlv = "dlv_canary_secret_id_77";
    let canary_dev = "dev_canary_secret_device_77";

    let w_tok = mint(
        &relay,
        CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: "tok_priv_w_77".into(),
            key_version: 1,
            relay_id: relay.relay_id().into(),
            mailbox_handle: canary_mb.into(),
            device_id: None,
            scope: CapabilityScope::Write {
                grant: WriteGrantKind::Contact,
            },
            issued_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
            max_payload_bytes: None,
        },
    );
    let r_tok = mint(
        &relay,
        CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: "tok_priv_r_77".into(),
            key_version: 1,
            relay_id: relay.relay_id().into(),
            mailbox_handle: canary_mb.into(),
            device_id: Some(canary_dev.into()),
            scope: CapabilityScope::Read,
            issued_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
            max_payload_bytes: None,
        },
    );
    let a_tok = mint(
        &relay,
        CapabilityClaims {
            version: PROTOCOL_VERSION,
            token_id: "tok_priv_a_77".into(),
            key_version: 1,
            relay_id: relay.relay_id().into(),
            mailbox_handle: canary_mb.into(),
            device_id: Some(canary_dev.into()),
            scope: CapabilityScope::Ack,
            issued_at_ms: SAMPLE_NOW_MS,
            expires_at_ms: SAMPLE_NOW_MS + 86_400_000,
            max_payload_bytes: None,
        },
    );

    // 1) 非法明文扩展字段被拒且绝不回显或写进日志
    let bad_json = serde_json::json!({
        "version": 1,
        "delivery_id": canary_dlv,
        "mailbox_handle": canary_mb,
        "expires_at_ms": SAMPLE_NOW_MS + 3_600_000,
        "payload_len": canary_payload.len(),
        "ciphertext_b64": canary_b64,
        "nickname": "CANARY_FORBIDDEN_NICKNAME_8831"
    });
    let bad_resp = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&bad_json)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
    let bad_text = bad_resp.text().await.unwrap();
    assert!(!bad_text.contains("CANARY_FORBIDDEN_NICKNAME_8831"));

    // 2) 伪造令牌触发 401
    let unauth_resp = client
        .get(format!("{}{}", relay.base_url(), PATH_GET_INBOX))
        .header(AUTHORIZATION, "Bearer CANARY_FAKE_BEARER_SECRET_4412")
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 3) 正常发 -> 收 -> 签收清理 -> 健康检查
    let post_resp: PostEnvelopeResponse = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_ENVELOPES))
        .header(AUTHORIZATION, format!("Bearer {w_tok}"))
        .json(&PostEnvelopeRequest::from_ciphertext(
            canary_dlv,
            canary_mb,
            SAMPLE_NOW_MS + 3_600_000,
            canary_payload,
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ack_t = post_resp.ack_token.unwrap();

    let inbox_resp = client
        .get(format!(
            "{}{}?cursor=0&limit=10",
            relay.base_url(),
            PATH_GET_INBOX
        ))
        .header(AUTHORIZATION, format!("Bearer {r_tok}"))
        .send()
        .await
        .unwrap();
    assert_eq!(inbox_resp.status(), StatusCode::OK);

    let rc_resp = client
        .post(format!("{}{}", relay.base_url(), PATH_POST_RECEIPTS))
        .header(AUTHORIZATION, format!("Bearer {a_tok}"))
        .json(&PostReceiptRequest {
            version: PROTOCOL_VERSION,
            relay_id: relay.relay_id().to_string(),
            mailbox_handle: canary_mb.to_string(),
            delivery_id: canary_dlv.to_string(),
            ack_token: ack_t,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(rc_resp.status(), StatusCode::OK);

    let health_raw = client
        .get(format!("{}{}", relay.base_url(), PATH_GET_HEALTH))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!health_raw.contains(canary_mb));
    assert!(!health_raw.contains(canary_dlv));
    assert!(!health_raw.contains("127.0.0.1"));

    drop(client);
    relay.shutdown().await;

    // 4) 硬断言实际捕获到全部 4 个端点的结构化日志，且不包含任何敏感片段
    let logs = String::from_utf8_lossy(&log_writer.buf.lock().unwrap()).to_string();
    assert!(
        logs.contains("relay_startup_reclaim_complete")
            && logs.contains("relay_request")
            && logs.contains("/v1/envelopes")
            && logs.contains("/v1/inbox")
            && logs.contains("/v1/receipts")
            && logs.contains("/v1/health"),
        "必须实际捕获到启动与全部 4 个端点的结构化请求日志，实际日志:\n{logs}"
    );
    for forbidden in [
        "WEIYI_CANARY_CIPHERTEXT_SECRET_99182",
        canary_b64.as_str(),
        "CANARY_FORBIDDEN_NICKNAME_8831",
        "CANARY_FAKE_BEARER_SECRET_4412",
        canary_mb,
        canary_dlv,
        canary_dev,
        w_tok.as_str(),
        r_tok.as_str(),
        a_tok.as_str(),
        "127.0.0.1",
    ] {
        assert!(
            !logs.contains(forbidden),
            "驿站日志绝不能包含敏感片段 `{forbidden}`，实际日志:\n{logs}"
        );
    }

    // 5) 签收清理 + WAL checkpoint 后扫描 SQLite 磁盘原文件，确认密文已被 secure_delete 彻底擦除
    let raw_db_bytes = std::fs::read(&db_path).expect("read relay.db");
    assert!(
        !raw_db_bytes
            .windows(canary_payload.len())
            .any(|w| w == canary_payload),
        "签收清理后 SQLite 磁盘页中不应残留已删除密文"
    );
}
