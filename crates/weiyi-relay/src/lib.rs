//! OpenChat 独立密文驿站库与进程入口。
//!
//! 暴露完整的嵌入式启动 API（[`RelayServer`]、[`RelayHandle`]、[`RelayConfig`]、[`Clock`]/[`MockClock`]），
//! 供 `weiyi-e2e` 与 `weiyi-core` 在同进程或多进程验收中启动独立双驿站实例（N1 / N2）。

pub mod bench;
pub mod clock;
pub mod config;
pub mod provision;
pub mod http;
pub mod metrics;
pub mod ratelimit;
pub mod server;
pub mod storage;
pub mod tls;

pub use bench::{
    current_process_memory_kib, run_benchmark, run_benchmark_paced, BenchOptions, BenchReport,
};
pub use clock::{Clock, MockClock, SystemClock};
pub use config::{ConfigError, RelayConfig, RelayLimits, SigningKeyConfig, TlsConfig};
pub use metrics::{MetricsSnapshot, RejectionCounts, RelayMetrics};
pub use ratelimit::{RateLimitExceeded, RateLimiter};
pub use server::{RelayError, RelayHandle, RelayServer};
pub use storage::{
    AcceptEnvelopeInput, AcceptEnvelopeOutcome, AckReceiptOutcome, InboxPage, ReclaimReport,
    RelayStorage, StorageError, StorageHealthSnapshot, StoredEnvelope,
};
pub use tls::{build_tls_acceptor, ensure_crypto_provider, TlsError};
pub use weiyi_protocol;
