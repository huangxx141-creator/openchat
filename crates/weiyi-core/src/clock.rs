//! 可注入时钟抽象：生产使用系统 UTC 毫秒时钟，测试可精确控制时间推进以验证 7 天硬边界。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 客户端领域时钟接口（返回 Unix UTC 毫秒时间戳）。
pub trait CoreClock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// 生产系统 UTC 时钟。
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl CoreClock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// 测试用可控单调时钟（支持自由设置与步进推进，线程安全）。
#[derive(Debug, Clone)]
pub struct ManualClock {
    now_ms: Arc<AtomicU64>,
}

impl ManualClock {
    pub fn new(initial_ms: u64) -> Self {
        Self {
            now_ms: Arc::new(AtomicU64::new(initial_ms)),
        }
    }

    pub fn set_ms(&self, ms: u64) {
        self.now_ms.store(ms, Ordering::SeqCst);
    }

    pub fn advance_ms(&self, delta_ms: u64) -> u64 {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }
}

impl CoreClock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}
