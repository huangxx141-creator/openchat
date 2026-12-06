//! OpenChat Rust 客户端领域核心。
//!
//! 模块边界：
//! - [`storage`]：SQLCipher 加密数据库、`MasterKeyProvider` 抽象、OpenMLS 同库事务桥接与可控故障点；
//! - [`mls`]：真实 OpenMLS（RFC 9420）单聊/群聊组会话封装；
//! - [`clock`]：可注入 UTC 毫秒时钟（生产系统时钟 / 测试可控单调时钟）；
//! - [`transport`]：对接 `weiyi-relay` `/v1` 端点的 HTTPS/HTTP 传输层；
//! - [`models`]：不含私钥与通知明文正文的脱敏领域视图与事件模型；
//! - [`client`]：`WeiYiClient` 统一领域门面（身份、加友、单聊、20 人群聊、双驿站收发与崩溃安全事务）。

pub mod client;
pub mod clock;
pub mod error;
pub mod mls;
pub mod models;
pub mod storage;
pub mod transport;

pub use client::{WeiYiClient, WeiYiClientConfig};
pub use clock::{CoreClock, ManualClock, SystemClock};
pub use error::{CoreError, CoreResult};
pub use models::*;
pub use storage::{
    Failpoint, KeystoreSecurityLevel, MasterKeyProvider, SqlCipherDb, SqlCipherKey,
    StaticMasterKeyProvider,
};
pub use transport::{HttpRelayTransport, RelayTransport, TransportError};
pub use weiyi_protocol;
