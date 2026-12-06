//! 可注入时钟抽象，支持生产 UTC 系统时钟与测试模拟时间推进/不可信时钟故障注入。

use std::fmt::Debug;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use weiyi_protocol::constants::MIN_SANE_UNIX_EPOCH_MS;

/// 驿站统一时钟接口（毫秒级 UTC 时间戳）。
pub trait Clock: Send + Sync + Debug {
    /// 返回当前 UTC Unix 毫秒时间戳。
    fn now_ms(&self) -> u64;

    /// 返回当前本地时钟是否处于可信状态（低于合理基准纪元或显式标记不可信时为 `false`）。
    fn is_trusted(&self) -> bool;
}

/// 生产环境系统 UTC 时钟，支持外部健康状态标记与最低合理时间基准校验。
#[derive(Debug)]
pub struct SystemClock {
    trusted: AtomicBool,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClock {
    pub fn new() -> Self {
        Self {
            trusted: AtomicBool::new(true),
        }
    }

    /// 显式标记系统时钟可信状态（例如主机 NTP 失步探针回调）。
    pub fn set_trusted(&self, trusted: bool) {
        self.trusted.store(trusted, Ordering::SeqCst);
    }
}

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(dur) => u64::try_from(dur.as_millis()).unwrap_or(u64::MAX),
            Err(_) => 0,
        }
    }

    fn is_trusted(&self) -> bool {
        if !self.trusted.load(Ordering::SeqCst) {
            return false;
        }
        self.now_ms() >= MIN_SANE_UNIX_EPOCH_MS
    }
}

/// 确定性测试时钟，支持自由推进时间及注入“时钟不可信”故障（用于验证 T04）。
#[derive(Debug)]
pub struct MockClock {
    now_ms: AtomicU64,
    trusted: AtomicBool,
}

impl MockClock {
    pub fn new(initial_ms: u64) -> Self {
        Self {
            now_ms: AtomicU64::new(initial_ms),
            trusted: AtomicBool::new(true),
        }
    }

    pub fn set_ms(&self, ms: u64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }

    pub fn advance_ms(&self, delta_ms: u64) -> u64 {
        let prev = self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
        prev.saturating_add(delta_ms)
    }

    pub fn advance_secs(&self, secs: u64) -> u64 {
        self.advance_ms(secs.saturating_mul(1_000))
    }

    pub fn advance_days(&self, days: u64) -> u64 {
        self.advance_ms(days.saturating_mul(86_400 * 1_000))
    }

    pub fn set_trusted(&self, trusted: bool) {
        self.trusted.store(trusted, Ordering::SeqCst);
    }
}

impl Clock for MockClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }

    fn is_trusted(&self) -> bool {
        if !self.trusted.load(Ordering::SeqCst) {
            return false;
        }
        self.now_ms() >= MIN_SANE_UNIX_EPOCH_MS
    }
}
