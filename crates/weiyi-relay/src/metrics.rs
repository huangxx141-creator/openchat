//! 脱敏聚合统计指标（仅统计计数与延迟，绝不记录信箱句柄、IP、推送令牌或用户标识）。

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use weiyi_protocol::error::ErrorCode;

/// 驿站脱敏分项拒收计数。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectionCounts {
    pub quota_exceeded: u64,
    pub rate_limited: u64,
    pub conflict_payload: u64,
    pub unauthorized: u64,
    pub forbidden_scope: u64,
    pub expired: u64,
    pub clock_untrusted: u64,
    pub payload_too_large: u64,
    pub invalid_request: u64,
    pub internal_error: u64,
}

impl RejectionCounts {
    pub fn total(&self) -> u64 {
        self.quota_exceeded
            + self.rate_limited
            + self.conflict_payload
            + self.unauthorized
            + self.forbidden_scope
            + self.expired
            + self.clock_untrusted
            + self.payload_too_large
            + self.invalid_request
            + self.internal_error
    }
}

/// 驿站脱敏运行指标快照。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetricsSnapshot {
    pub envelopes_accepted_total: u64,
    pub envelopes_idempotent_total: u64,
    pub envelopes_tombstone_hit_total: u64,
    pub inbox_fetches_total: u64,
    pub receipts_acked_total: u64,
    pub reclaimed_envelopes_total: u64,
    pub reclaimed_tombstones_total: u64,
    pub last_reclaim_lag_ms: u64,
    pub last_reclaim_at_ms: u64,
    pub rejected_total: u64,
    pub rejected: RejectionCounts,
}

/// 线程安全无锁原子统计器。
#[derive(Debug, Default)]
pub struct RelayMetrics {
    envelopes_accepted_total: AtomicU64,
    envelopes_idempotent_total: AtomicU64,
    envelopes_tombstone_hit_total: AtomicU64,
    inbox_fetches_total: AtomicU64,
    receipts_acked_total: AtomicU64,
    reclaimed_envelopes_total: AtomicU64,
    reclaimed_tombstones_total: AtomicU64,
    last_reclaim_lag_ms: AtomicU64,
    last_reclaim_at_ms: AtomicU64,

    rejected_quota_exceeded: AtomicU64,
    rejected_rate_limited: AtomicU64,
    rejected_conflict_payload: AtomicU64,
    rejected_unauthorized: AtomicU64,
    rejected_forbidden_scope: AtomicU64,
    rejected_expired: AtomicU64,
    rejected_clock_untrusted: AtomicU64,
    rejected_payload_too_large: AtomicU64,
    rejected_invalid_request: AtomicU64,
    rejected_internal_error: AtomicU64,
}

impl RelayMetrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn inc_accepted(&self) {
        self.envelopes_accepted_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_idempotent(&self) {
        self.envelopes_idempotent_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_tombstone_hit(&self) {
        self.envelopes_tombstone_hit_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_inbox_fetch(&self) {
        self.inbox_fetches_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_receipt_acked(&self) {
        self.receipts_acked_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_reclaim(&self, envelopes: u64, tombstones: u64, lag_ms: u64, now_ms: u64) {
        if envelopes > 0 {
            self.reclaimed_envelopes_total
                .fetch_add(envelopes, Ordering::Relaxed);
        }
        if tombstones > 0 {
            self.reclaimed_tombstones_total
                .fetch_add(tombstones, Ordering::Relaxed);
        }
        self.last_reclaim_lag_ms.store(lag_ms, Ordering::Relaxed);
        self.last_reclaim_at_ms.store(now_ms, Ordering::Relaxed);
    }

    pub fn record_rejection(&self, code: ErrorCode) {
        match code {
            ErrorCode::QuotaExceeded => {
                self.rejected_quota_exceeded.fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::RateLimited => {
                self.rejected_rate_limited.fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::ConflictPayload => {
                self.rejected_conflict_payload
                    .fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::Unauthorized => {
                self.rejected_unauthorized.fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::ForbiddenScope => {
                self.rejected_forbidden_scope
                    .fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::Expired => {
                self.rejected_expired.fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::ClockUntrusted => {
                self.rejected_clock_untrusted
                    .fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::PayloadTooLarge => {
                self.rejected_payload_too_large
                    .fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::InvalidRequest => {
                self.rejected_invalid_request
                    .fetch_add(1, Ordering::Relaxed);
            }
            ErrorCode::InternalError => {
                self.rejected_internal_error.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn snapshot(&self) -> MetricsSnapshot {
        let rejected = RejectionCounts {
            quota_exceeded: self.rejected_quota_exceeded.load(Ordering::Relaxed),
            rate_limited: self.rejected_rate_limited.load(Ordering::Relaxed),
            conflict_payload: self.rejected_conflict_payload.load(Ordering::Relaxed),
            unauthorized: self.rejected_unauthorized.load(Ordering::Relaxed),
            forbidden_scope: self.rejected_forbidden_scope.load(Ordering::Relaxed),
            expired: self.rejected_expired.load(Ordering::Relaxed),
            clock_untrusted: self.rejected_clock_untrusted.load(Ordering::Relaxed),
            payload_too_large: self.rejected_payload_too_large.load(Ordering::Relaxed),
            invalid_request: self.rejected_invalid_request.load(Ordering::Relaxed),
            internal_error: self.rejected_internal_error.load(Ordering::Relaxed),
        };
        MetricsSnapshot {
            envelopes_accepted_total: self.envelopes_accepted_total.load(Ordering::Relaxed),
            envelopes_idempotent_total: self.envelopes_idempotent_total.load(Ordering::Relaxed),
            envelopes_tombstone_hit_total: self
                .envelopes_tombstone_hit_total
                .load(Ordering::Relaxed),
            inbox_fetches_total: self.inbox_fetches_total.load(Ordering::Relaxed),
            receipts_acked_total: self.receipts_acked_total.load(Ordering::Relaxed),
            reclaimed_envelopes_total: self.reclaimed_envelopes_total.load(Ordering::Relaxed),
            reclaimed_tombstones_total: self.reclaimed_tombstones_total.load(Ordering::Relaxed),
            last_reclaim_lag_ms: self.last_reclaim_lag_ms.load(Ordering::Relaxed),
            last_reclaim_at_ms: self.last_reclaim_at_ms.load(Ordering::Relaxed),
            rejected_total: rejected.total(),
            rejected,
        }
    }
}
