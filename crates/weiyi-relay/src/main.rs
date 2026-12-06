//! OpenChat 独立驿站进程可执行入口。
//!
//! 子命令：
//! - `serve`：加载 TOML 与环境变量配置并启动 HTTPS/HTTP 驿站进程，支持优雅停机与 SQLite WAL checkpoint；
//! - `gen-secret`：生成密码学随机 32 字节十六进制签名密钥；
//! - `check-config`：静默校验配置文件与安全边界；
//! - `check-health`：探测 `/v1/health`（适用于 Docker `HEALTHCHECK` 与运维监控）；
//! - `bench`：执行并发吞吐与延迟压测并输出 JSON 汇总报告。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use rand::RngCore;
use tracing_subscriber::EnvFilter;
use weiyi_protocol::wire::{ClockHealth, HealthResponse, HealthStatus};
use weiyi_relay::bench::{run_benchmark_paced, BenchOptions};
use weiyi_relay::clock::SystemClock;
use weiyi_relay::config::RelayConfig;
use weiyi_relay::server::RelayServer;
use weiyi_relay::tls::ensure_crypto_provider;
use weiyi_relay::provision;

#[derive(Debug, Parser)]
#[command(
    name = "weiyi-relay",
    version,
    about = "OpenChat 独立去中心化密文驿站"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// 启动独立驿站服务
    Serve {
        /// TOML 配置文件路径
        #[arg(long, env = "WEIYI_RELAY_CONFIG")]
        config: PathBuf,
        /// 是否使用 JSON 结构化日志格式（默认 true，适合生产日志采集）
        #[arg(long, default_value_t = true)]
        json_logs: bool,
    },
    /// 生成 32 字节（64 位十六进制）随机签名密钥
    GenSecret,
    /// 由驿站管理员为指定设备离线签发配置；输出文件含秘密，不得公开。
    ProvisionDevice {
        #[arg(long, env = "WEIYI_RELAY_CONFIG")]
        config: PathBuf,
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        device_id: String,
        /// 续签时沿用原永久信箱；不指定则新建随机信箱。
        #[arg(long)]
        mailbox_handle: Option<String>,
        /// 双站邀请需要时，两位管理员可指定同一随机临时信箱标识。
        #[arg(long)]
        temp_mailbox_handle: Option<String>,
        #[arg(long)]
        output: PathBuf,
    },
    /// 校验 TOML 配置与环境变量覆盖是否合法
    CheckConfig {
        #[arg(long, env = "WEIYI_RELAY_CONFIG")]
        config: PathBuf,
    },
    /// 探活检测 `GET /v1/health`（容器 HEALTHCHECK / 监控用）
    CheckHealth {
        #[arg(long)]
        url: String,
        #[arg(long)]
        ca_cert: Option<PathBuf>,
        /// 仅允许对本机回环自签名 TLS 跳过证书链校验（容器内 HEALTHCHECK 专用）
        #[arg(long, default_value_t = false)]
        insecure_localhost: bool,
    },
    /// 运行驿站并发收发清理压测（1 vCPU / 512 MiB 基线评估）
    Bench {
        /// 外部驿站基础 URL；省略时自动启动内嵌驿站进行本地基准测试
        #[arg(long)]
        url: Option<String>,
        #[arg(long, default_value = "relay-bench-n1")]
        relay_id: String,
        #[arg(long)]
        signing_key_hex: Option<String>,
        #[arg(long, default_value_t = 1)]
        key_version: u32,
        #[arg(long)]
        ca_cert: Option<PathBuf>,
        #[arg(long, default_value_t = 15)]
        duration_secs: u64,
        #[arg(long, default_value_t = 8)]
        workers: usize,
        #[arg(long, default_value_t = 32)]
        mailboxes: usize,
        #[arg(long, default_value_t = 1024)]
        payload_bytes: usize,
        /// 可选恒定发件速率目标（封/秒，例如 10.0 表示 100 并发下按 10 封/秒均匀错峰压测；不指定则全速压测）
        #[arg(long)]
        target_rate_per_sec: Option<f64>,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    ensure_crypto_provider();

    match cli.command {
        Command::ProvisionDevice { config, base_url, device_id, mailbox_handle, temp_mailbox_handle, output } => {
            let cfg = RelayConfig::from_toml_file(config)?;
            let bundle = provision::issue(&cfg, &base_url, &device_id, mailbox_handle, temp_mailbox_handle)?;
            provision::write_private(&output, &bundle)?;
            eprintln!("设备配置已写入新文件。仅通过可信私有渠道交付，不要当成加友邀请分享。");
            Ok(())
        }
        Command::GenSecret => {
            let mut key = [0u8; 32];
            rand::rng().fill_bytes(&mut key);
            println!("{}", hex::encode(key));
            Ok(())
        }
        Command::CheckConfig { config } => {
            let cfg = RelayConfig::from_toml_file(&config)?;
            println!(
                "config ok: relay_id={}, bind_addr={}, tls_enabled={}, max_retention_ms={}",
                cfg.relay_id,
                cfg.bind_addr,
                cfg.tls.is_some(),
                cfg.limits.max_retention_ms
            );
            Ok(())
        }
        Command::CheckHealth {
            url,
            ca_cert,
            insecure_localhost,
        } => {
            let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(5));
            if let Some(ca_path) = ca_cert {
                let pem = std::fs::read(ca_path)?;
                builder = builder.add_root_certificate(reqwest::Certificate::from_pem(&pem)?);
            }
            if insecure_localhost {
                let is_loopback = url.starts_with("https://127.0.0.1")
                    || url.starts_with("https://localhost")
                    || url.starts_with("https://[::1]");
                if !is_loopback {
                    return Err("--insecure-localhost 仅允许用于本机回环地址".into());
                }
                builder = builder.danger_accept_invalid_certs(true);
            }
            let client = builder.build()?;
            let resp = client.get(&url).send().await?;
            if !resp.status().is_success() {
                return Err(format!("health endpoint returned HTTP {}", resp.status()).into());
            }
            let health: HealthResponse = resp.json().await?;
            if health.clock_health != ClockHealth::Healthy
                || matches!(health.status, HealthStatus::ClockUntrusted)
            {
                return Err(format!("relay unhealthy: {:?}", health.status).into());
            }
            println!(
                "healthy: relay_id={} status={:?} queued={} reclaim_lag_ms={}",
                health.relay_id, health.status, health.queued_envelopes, health.reclaim_lag_ms
            );
            Ok(())
        }
        Command::Bench {
            url,
            relay_id,
            signing_key_hex,
            key_version,
            ca_cert,
            duration_secs,
            workers,
            mailboxes,
            payload_bytes,
            target_rate_per_sec,
        } => {
            let report = run_benchmark_paced(
                BenchOptions {
                    url,
                    relay_id,
                    signing_key_hex,
                    key_version,
                    ca_cert,
                    duration_secs,
                    workers,
                    mailboxes,
                    payload_bytes,
                },
                target_rate_per_sec,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if report.lost_envelopes > 0 {
                return Err(format!("压测检测到丢信: {}", report.lost_envelopes).into());
            }
            Ok(())
        }
        Command::Serve { config, json_logs } => {
            init_sanitized_tracing(json_logs);
            let cfg = RelayConfig::from_toml_file(&config)?;
            let handle = RelayServer::start(cfg, Arc::new(SystemClock::new())).await?;
            tracing::info!(
                listen_addr = %handle.local_addr(),
                tls_enabled = handle.is_tls_enabled(),
                "weiyi_relay_started"
            );
            wait_for_shutdown_signal().await;
            tracing::info!("weiyi_relay_shutting_down");
            handle.shutdown().await;
            tracing::info!("weiyi_relay_stopped");
            Ok(())
        }
    }
}

fn init_sanitized_tracing(json_logs: bool) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("weiyi_relay=info,warn"));
    if json_logs {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .with_target(false)
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .try_init();
    }
}

#[cfg(unix)]
async fn wait_for_shutdown_signal() {
    use tokio::signal::unix::{signal, SignalKind};
    let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
