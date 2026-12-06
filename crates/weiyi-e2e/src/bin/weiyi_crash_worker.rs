//! OpenChat T02 独立子进程崩溃注入执行器（`weiyi-crash-worker`）。
//!
//! 用于在真实独立操作系统进程中触发三个关键崩溃点并**不执行任何清理析构与 WAL checkpoint 直接硬退出**：
//! - `before_commit`：接收解密与写入后、SQLCipher COMMIT 前中止（退出码 42）；
//! - `after_commit_before_ack`：接收同库事务 COMMIT 后、向驿站发送清理 ACK 前中止（退出码 43）；
//! - `after_encrypt_before_send`：发件同库事务加密+写 Outbox 后、网络发送前中止（退出码 44）；
//! - `sync_normal`：作为全新进程重新打开同一 SQLCipher 文件执行恢复同步并输出 JSON `SyncReport`（退出码 0）。

use std::path::PathBuf;
use std::sync::Arc;

use weiyi_core::{
    CoreError, Failpoint, HttpRelayTransport, KeystoreSecurityLevel, ManualClock, SqlCipherKey,
    StaticMasterKeyProvider, WeiYiClient,
};

fn parse_arg(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn main() {
    weiyi_relay::ensure_crypto_provider();
    let args: Vec<String> = std::env::args().collect();

    let db_path = PathBuf::from(parse_arg(&args, "--db").expect("缺少 --db 参数"));
    let key_hex = parse_arg(&args, "--key-hex").expect("缺少 --key-hex 参数");
    let now_ms: u64 = parse_arg(&args, "--now-ms")
        .expect("缺少 --now-ms 参数")
        .parse()
        .expect("--now-ms 必须为 u64");
    let mode = parse_arg(&args, "--mode").expect("缺少 --mode 参数");
    let ca_pem_path = parse_arg(&args, "--ca-pem").map(PathBuf::from);
    let extra_ca_pem = ca_pem_path.map(|p| std::fs::read(&p).expect("读取 --ca-pem 失败"));

    let key = SqlCipherKey::from_hex(&key_hex).expect("解析 --key-hex 失败");
    let provider = StaticMasterKeyProvider::new(key, KeystoreSecurityLevel::StrongBox);
    let clock = Arc::new(ManualClock::new(now_ms));
    let transport = Arc::new(
        HttpRelayTransport::new(false, extra_ca_pem.as_deref()).expect("构建 HTTPS 传输失败"),
    );

    let mut client = WeiYiClient::open_with_deps(&db_path, &provider, clock, transport, false)
        .expect("子进程打开 SQLCipher 数据库失败");

    match mode.as_str() {
        "before_commit" => {
            client.set_failpoint(Failpoint::BeforeCommit);
            match client.sync_now() {
                Err(CoreError::FailpointTriggered(tag)) if tag == "before_commit" => {
                    // 故意泄露句柄并不执行 WAL checkpoint 直接硬退出，模拟真实进程骤停
                    std::mem::forget(client);
                    std::process::exit(42);
                }
                other => {
                    eprintln!("预期触发 Failpoint::BeforeCommit，实际得到: {other:?}");
                    std::process::exit(10);
                }
            }
        }
        "after_commit_before_ack" => {
            client.set_failpoint(Failpoint::AfterCommitBeforeAck);
            match client.sync_now() {
                Err(CoreError::FailpointTriggered(tag)) if tag == "after_commit_before_ack" => {
                    std::mem::forget(client);
                    std::process::exit(43);
                }
                other => {
                    eprintln!("预期触发 Failpoint::AfterCommitBeforeAck，实际得到: {other:?}");
                    std::process::exit(11);
                }
            }
        }
        "after_encrypt_before_send" => {
            let conv_id = parse_arg(&args, "--conv-id").expect("缺少 --conv-id 参数");
            let body = parse_arg(&args, "--body").expect("缺少 --body 参数");
            client.set_failpoint(Failpoint::AfterEncryptBeforeSend);
            match client.send_text_message(&conv_id, &body, false) {
                Err(CoreError::FailpointTriggered(tag)) if tag == "after_encrypt_before_send" => {
                    std::mem::forget(client);
                    std::process::exit(44);
                }
                other => {
                    eprintln!("预期触发 Failpoint::AfterEncryptBeforeSend，实际得到: {other:?}");
                    std::process::exit(12);
                }
            }
        }
        "sync_normal" => {
            let report = client.sync_now().expect("子进程恢复同步失败");
            let json = serde_json::to_string(&report).expect("序列化 SyncReport 失败");
            client.close().expect("子进程关闭客户端失败");
            println!("{json}");
        }
        other => {
            eprintln!("不支持的 --mode: {other}");
            std::process::exit(2);
        }
    }
}
