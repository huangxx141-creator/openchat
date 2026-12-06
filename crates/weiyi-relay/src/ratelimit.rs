//! 内存固定窗口限流器：采用不可逆哈希桶键且内存有硬上限，不保留原始信箱句柄或来源 IP。

use std::collections::HashMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

const MAX_TRACKED_BUCKETS: usize = 16_384;

/// 触发限流后的退避建议。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitExceeded {
    pub retry_after_secs: u64,
}

#[derive(Debug, Clone, Copy)]
struct WindowCounter {
    window_start_ms: u64,
    count: u32,
}

/// 面向 512 MiB 低内存环境的有界限流器。
#[derive(Debug)]
pub struct RateLimiter {
    window_ms: u64,
    buckets: Mutex<HashMap<[u8; 32], WindowCounter>>,
}

impl RateLimiter {
    pub fn new(window_secs: u64) -> Self {
        let window_ms = window_secs.max(1).saturating_mul(1_000);
        Self {
            window_ms,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// 检查并扣减指定动作与抽象主体的窗口配额。
    pub fn check_and_record(
        &self,
        action_tag: &str,
        subject_key: &str,
        limit: u32,
        now_ms: u64,
    ) -> Result<(), RateLimitExceeded> {
        if limit == 0 {
            return Err(RateLimitExceeded {
                retry_after_secs: (self.window_ms / 1_000).max(1),
            });
        }

        // 用 SHA-256 哈希做桶键，不在内存结构中明文保留信箱句柄或令牌标识。
        let mut hasher = Sha256::new();
        hasher.update(action_tag.as_bytes());
        hasher.update(b":");
        hasher.update(subject_key.as_bytes());
        let key: [u8; 32] = hasher.finalize().into();

        let mut map = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if map.len() >= MAX_TRACKED_BUCKETS && !map.contains_key(&key) {
            map.retain(|_, v| {
                now_ms >= v.window_start_ms && now_ms - v.window_start_ms < self.window_ms
            });
            if map.len() >= MAX_TRACKED_BUCKETS {
                let mut oldest: Vec<([u8; 32], u64)> =
                    map.iter().map(|(k, v)| (*k, v.window_start_ms)).collect();
                oldest.sort_by_key(|(_, ts)| *ts);
                let drop_n = (map.len() / 4).max(1);
                for (k, _) in oldest.into_iter().take(drop_n) {
                    map.remove(&k);
                }
            }
        }

        let entry = map.entry(key).or_insert(WindowCounter {
            window_start_ms: now_ms,
            count: 0,
        });

        if now_ms < entry.window_start_ms || now_ms - entry.window_start_ms >= self.window_ms {
            entry.window_start_ms = now_ms;
            entry.count = 1;
            return Ok(());
        }

        let elapsed = now_ms - entry.window_start_ms;
        if entry.count >= limit {
            let remaining_ms = self.window_ms.saturating_sub(elapsed).max(1_000);
            let retry_after_secs = remaining_ms.div_ceil(1_000);
            return Err(RateLimitExceeded { retry_after_secs });
        }

        entry.count = entry.count.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_enforces_window_and_resets() {
        let limiter = RateLimiter::new(10);
        let t0 = 1_750_000_000_000;
        assert!(limiter.check_and_record("post", "mb1", 2, t0).is_ok());
        assert!(limiter
            .check_and_record("post", "mb1", 2, t0 + 1_000)
            .is_ok());
        let err = limiter
            .check_and_record("post", "mb1", 2, t0 + 2_000)
            .unwrap_err();
        assert_eq!(err.retry_after_secs, 8);

        assert!(limiter
            .check_and_record("post", "mb1", 2, t0 + 10_000)
            .is_ok());
    }
}
