//! 基于 SQLite（WAL + synchronous=FULL + secure_delete=ON）的驿站持久化队列存储。
//!
//! 严格保证：
//! - 只存储外层投递元数据与不透明密文字节，严禁解析、索引或记录密文正文；
//! - 同 `(mailbox_handle, delivery_id)` 同 SHA-256 哈希幂等返回原接纳结果且不续期，异哈希返回 409 冲突；
//! - 签收清理后立即删除密文并写入不含正文的短期墓碑直至原固定到期，防止重传复活；
//! - 读路径第一时间过滤已到期信封；
//! - 高水位满配额时拒收新单，绝不覆盖或挤掉已承诺保留的未到期旧信；
//! - 持久化能力令牌撤销表、信箱设备绑定表与信箱令牌版本轮换下限表。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use subtle::ConstantTimeEq;
use thiserror::Error;
use weiyi_protocol::capability::{
    mint_replica_ack_token, verify_replica_ack_token, CapabilityKeyRing, RelaySigningKey,
    RevocationEntry, RevocationLookup, RevocationReason,
};
use weiyi_protocol::constants::PROTOCOL_VERSION;
use weiyi_protocol::error::ProtocolError;
use weiyi_protocol::wire::{compute_effective_expires_at_ms, EnvelopeAcceptStatus, ReceiptStatus};

use crate::config::RelayLimits;

const CURRENT_SCHEMA_VERSION: i64 = 1;

/// 存储层错误分类（由 HTTP 边界映射为标准协议 `ErrorCode`）。
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("数据库 I/O 或创建目录失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite 操作失败: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("数据目录所属节点不匹配：期望 {expected}，实际 {actual}")]
    RelayIdMismatch { expected: String, actual: String },
    #[error("协议边界校验失败: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("同 delivery_id 存在不同密文摘要冲突")]
    ConflictPayload,
    #[error("节点、信箱或临时邀请配额达到高水位")]
    QuotaExceeded,
    #[error("清理凭据（ack_token）与本节点本副本不匹配")]
    InvalidAckToken,
    #[error("设备与目标信箱绑定不匹配")]
    WrongDeviceBinding,
}

/// 写入新信封输入（已完成外层 DTO 校验与 Write 能力令牌鉴权）。
#[derive(Debug, Clone)]
pub struct AcceptEnvelopeInput<'a> {
    pub version: u8,
    pub mailbox_handle: &'a str,
    pub delivery_id: &'a str,
    pub expires_at_ms: u64,
    pub ciphertext: &'a [u8],
    pub payload_sha256_hex: &'a str,
    /// 若来自临时邀请写令牌，提供 `(token_id, max_envelopes)` 持久化写入次数配额。
    pub invite_quota: Option<(&'a str, u32)>,
}

/// 持久接纳结果（首次接纳、幂等命中或已签收墓碑命中）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptEnvelopeOutcome {
    pub status: EnvelopeAcceptStatus,
    pub accepted_at_ms: u64,
    pub effective_expires_at_ms: u64,
    pub ack_token: Option<String>,
}

/// 收件箱拉取返回的单条未过期信封记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEnvelope {
    pub seq: u64,
    pub version: u8,
    pub delivery_id: String,
    pub mailbox_handle: String,
    pub accepted_at_ms: u64,
    pub expires_at_ms: u64,
    pub payload_len: usize,
    pub ciphertext: Vec<u8>,
    pub ack_token: String,
}

/// 分页拉取结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxPage {
    pub items: Vec<StoredEnvelope>,
    pub next_cursor: Option<u64>,
    pub has_more: bool,
}

/// 签收清理结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AckReceiptOutcome {
    pub status: ReceiptStatus,
    pub tombstone_until_ms: u64,
}

/// 单次过期回收统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReclaimReport {
    pub envelopes_deleted: u64,
    pub tombstones_deleted: u64,
    pub revoked_tokens_deleted: u64,
    pub lag_ms: u64,
}

/// 供 `/v1/health` 使用的纯脱敏聚合统计（绝不包含信箱句柄、IP 或用户标识）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageHealthSnapshot {
    pub queued_envelopes: u64,
    pub queued_bytes: u64,
    pub oldest_envelope_age_ms: Option<u64>,
    pub pending_reclaim_lag_ms: u64,
    pub active_tombstones: u64,
    pub quota_high_watermark_active: bool,
}

/// SQLite 持久化驿站存储引擎。
#[derive(Debug)]
pub struct RelayStorage {
    db_path: PathBuf,
    relay_id: String,
    limits: RelayLimits,
    conn: Mutex<Connection>,
}

impl RelayStorage {
    /// 打开或初始化位于 `data_dir/relay.db` 的 SQLite WAL 存储库。
    pub fn open(
        data_dir: impl AsRef<Path>,
        relay_id: impl Into<String>,
        limits: RelayLimits,
    ) -> Result<Self, StorageError> {
        let data_dir = data_dir.as_ref();
        std::fs::create_dir_all(data_dir)?;
        let db_path = data_dir.join("relay.db");
        let relay_id = relay_id.into();

        let conn = Connection::open(&db_path)?;
        configure_connection(&conn)?;
        init_schema(&conn, &relay_id)?;

        Ok(Self {
            db_path,
            relay_id,
            limits,
            conn: Mutex::new(conn),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn relay_id(&self) -> &str {
        &self.relay_id
    }

    /// 原子接纳密文投递：处理幂等、冲突拒收、防复活墓碑、7 天到期上限、邀请配额与高水位。
    pub fn accept_envelope(
        &self,
        input: &AcceptEnvelopeInput<'_>,
        signing_key: &RelaySigningKey,
        now_ms: u64,
    ) -> Result<AcceptEnvelopeOutcome, StorageError> {
        let now_i64 = u64_to_i64(now_ms);
        let payload_len = input.ciphertext.len() as i64;

        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 1) 检查活动队列中是否已有同一 (mailbox_handle, delivery_id)
        let existing: Option<(String, i64, i64, String)> = tx
            .query_row(
                "SELECT payload_sha256_hex, accepted_at_ms, effective_expires_at_ms, ack_token
                 FROM envelopes
                 WHERE mailbox_handle = ?1 AND delivery_id = ?2",
                params![input.mailbox_handle, input.delivery_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;

        if let Some((existing_hash, accepted_at_ms, effective_expires_at_ms, ack_token)) = existing
        {
            if !ct_str_eq(&existing_hash, input.payload_sha256_hex) {
                return Err(StorageError::ConflictPayload);
            }
            let effective_exp_u64 = effective_expires_at_ms.max(0) as u64;
            if effective_exp_u64 <= now_ms {
                // 已到期但后台尚未清理的副本，重放/搬运绝不续期！
                return Err(StorageError::Protocol(ProtocolError::EnvelopeExpired {
                    expires_at_ms: effective_exp_u64,
                    now_ms,
                }));
            }
            tx.commit()?;
            return Ok(AcceptEnvelopeOutcome {
                status: EnvelopeAcceptStatus::DuplicateIdempotent,
                accepted_at_ms: accepted_at_ms.max(0) as u64,
                effective_expires_at_ms: effective_exp_u64,
                ack_token: Some(ack_token),
            });
        }

        // 2) 检查防复活墓碑表：未到原固定到期前绝不把已签收副本重新入队
        let tomb: Option<(String, i64, i64)> = tx
            .query_row(
                "SELECT payload_sha256_hex, accepted_at_ms, original_expires_at_ms
                 FROM tombstones
                 WHERE mailbox_handle = ?1 AND delivery_id = ?2",
                params![input.mailbox_handle, input.delivery_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        if let Some((tomb_hash, accepted_at_ms, original_expires_at_ms)) = tomb {
            let orig_exp_u64 = original_expires_at_ms.max(0) as u64;
            if orig_exp_u64 > now_ms {
                if !ct_str_eq(&tomb_hash, input.payload_sha256_hex) {
                    return Err(StorageError::ConflictPayload);
                }
                tx.commit()?;
                return Ok(AcceptEnvelopeOutcome {
                    status: EnvelopeAcceptStatus::AlreadyAcknowledged,
                    accepted_at_ms: accepted_at_ms.max(0) as u64,
                    effective_expires_at_ms: orig_exp_u64,
                    ack_token: None,
                });
            } else {
                tx.execute(
                    "DELETE FROM tombstones WHERE mailbox_handle = ?1 AND delivery_id = ?2",
                    params![input.mailbox_handle, input.delivery_id],
                )?;
            }
        }

        // 3) 校验 7 天到期硬规则与时钟窗口（先于配额扣减校验）
        let computed_exp = compute_effective_expires_at_ms(
            input.expires_at_ms,
            now_ms,
            self.limits.max_future_expiry_skew_ms,
        )?;
        let retention_cap = now_ms.saturating_add(self.limits.max_retention_ms);
        let effective_expires_at_ms = computed_exp.min(retention_cap);
        if effective_expires_at_ms <= now_ms {
            return Err(StorageError::Protocol(ProtocolError::EnvelopeExpired {
                expires_at_ms: effective_expires_at_ms,
                now_ms,
            }));
        }

        // 4) 检查临时邀请信箱写入上限（幂等重试在步骤 1/2 已提前返回，不重复扣减次数）
        if let Some((invite_token_id, token_max_envelopes)) = input.invite_quota {
            let effective_cap = token_max_envelopes.min(self.limits.max_invite_writes_cap);
            let current_writes: u32 = tx
                .query_row(
                    "SELECT write_count FROM invite_mailbox_usage
                     WHERE mailbox_handle = ?1 AND token_id = ?2",
                    params![input.mailbox_handle, invite_token_id],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(0);
            if current_writes >= effective_cap {
                return Err(StorageError::QuotaExceeded);
            }
        }

        // 5) 节点总高水位与单信箱配额校验（仅计未到期信封，绝不覆盖或挤掉已承诺未到期旧信！）
        let (total_count, total_bytes): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(payload_len), 0)
             FROM envelopes
             WHERE effective_expires_at_ms > ?1",
            params![now_i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        if (total_count.max(0) as usize).saturating_add(1) > self.limits.max_total_envelopes
            || (total_bytes.max(0) as u64).saturating_add(payload_len.max(0) as u64)
                > self.limits.max_total_storage_bytes
        {
            return Err(StorageError::QuotaExceeded);
        }

        let (mb_count, mb_bytes): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(payload_len), 0)
             FROM envelopes
             WHERE mailbox_handle = ?1 AND effective_expires_at_ms > ?2",
            params![input.mailbox_handle, now_i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        if (mb_count.max(0) as usize).saturating_add(1) > self.limits.max_mailbox_messages
            || (mb_bytes.max(0) as u64).saturating_add(payload_len.max(0) as u64)
                > self.limits.max_mailbox_bytes
        {
            return Err(StorageError::QuotaExceeded);
        }

        // 6) 使用协议层规范签发绑定于 (relay_id, mailbox_handle, delivery_id, payload_sha256_hex) 的 ack_token
        let ack_token = mint_replica_ack_token(
            signing_key,
            &self.relay_id,
            input.mailbox_handle,
            input.delivery_id,
            input.payload_sha256_hex,
        );

        tx.execute(
            "INSERT INTO envelopes (
                mailbox_handle,
                delivery_id,
                version,
                payload_sha256_hex,
                payload_len,
                ciphertext,
                accepted_at_ms,
                effective_expires_at_ms,
                ack_token
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                input.mailbox_handle,
                input.delivery_id,
                i64::from(input.version),
                input.payload_sha256_hex,
                payload_len,
                input.ciphertext,
                now_i64,
                u64_to_i64(effective_expires_at_ms),
                &ack_token,
            ],
        )?;

        if let Some((invite_token_id, _)) = input.invite_quota {
            tx.execute(
                "INSERT INTO invite_mailbox_usage (mailbox_handle, token_id, write_count)
                 VALUES (?1, ?2, 1)
                 ON CONFLICT(mailbox_handle, token_id)
                 DO UPDATE SET write_count = write_count + 1",
                params![input.mailbox_handle, invite_token_id],
            )?;
        }

        tx.commit()?;

        Ok(AcceptEnvelopeOutcome {
            status: EnvelopeAcceptStatus::Accepted,
            accepted_at_ms: now_ms,
            effective_expires_at_ms,
            ack_token: Some(ack_token),
        })
    }

    /// 稳定单调递增游标分页拉取未到期信封（读路径实时剔除过期项，支持至少一次重复拉取）。
    pub fn fetch_inbox(
        &self,
        mailbox_handle: &str,
        cursor: u64,
        limit: u32,
        now_ms: u64,
    ) -> Result<InboxPage, StorageError> {
        let clamped_limit = limit.clamp(1, self.limits.max_page_limit) as usize;
        let query_limit = i64::try_from(clamped_limit.saturating_add(1)).unwrap_or(i64::MAX);
        let cursor_i64 = u64_to_i64(cursor);
        let now_i64 = u64_to_i64(now_ms);

        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut stmt = conn.prepare_cached(
            "SELECT seq, version, delivery_id, mailbox_handle, accepted_at_ms,
                    effective_expires_at_ms, payload_len, ciphertext, ack_token
             FROM envelopes
             WHERE mailbox_handle = ?1
               AND seq > ?2
               AND effective_expires_at_ms > ?3
             ORDER BY seq ASC
             LIMIT ?4",
        )?;

        let rows = stmt.query_map(
            params![mailbox_handle, cursor_i64, now_i64, query_limit],
            |row| {
                let seq: i64 = row.get(0)?;
                let version: i64 = row.get(1)?;
                let accepted_at_ms: i64 = row.get(4)?;
                let expires_at_ms: i64 = row.get(5)?;
                let payload_len: i64 = row.get(6)?;
                Ok(StoredEnvelope {
                    seq: seq.max(0) as u64,
                    version: u8::try_from(version).unwrap_or(PROTOCOL_VERSION),
                    delivery_id: row.get(2)?,
                    mailbox_handle: row.get(3)?,
                    accepted_at_ms: accepted_at_ms.max(0) as u64,
                    expires_at_ms: expires_at_ms.max(0) as u64,
                    payload_len: payload_len.max(0) as usize,
                    ciphertext: row.get(7)?,
                    ack_token: row.get(8)?,
                })
            },
        )?;

        let mut items = Vec::with_capacity(clamped_limit.saturating_add(1));
        for item in rows {
            items.push(item?);
        }

        let has_more = items.len() > clamped_limit;
        if has_more {
            items.truncate(clamped_limit);
        }
        let next_cursor = items.last().map(|it| it.seq);

        Ok(InboxPage {
            items,
            next_cursor,
            has_more,
        })
    }

    /// 校验本节点本副本 `ack_token` 并幂等清理密文、写入不含正文的防复活墓碑至原固定到期。
    pub fn ack_receipt(
        &self,
        mailbox_handle: &str,
        delivery_id: &str,
        presented_ack_token: &str,
        key_ring: &CapabilityKeyRing,
        now_ms: u64,
    ) -> Result<AckReceiptOutcome, StorageError> {
        let now_i64 = u64_to_i64(now_ms);
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 1) 优先匹配活动队列中的未清理副本
        let existing: Option<(String, i64, i64, String)> = tx
            .query_row(
                "SELECT payload_sha256_hex, accepted_at_ms, effective_expires_at_ms, ack_token
                 FROM envelopes
                 WHERE mailbox_handle = ?1 AND delivery_id = ?2",
                params![mailbox_handle, delivery_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;

        if let Some((
            payload_sha256_hex,
            accepted_at_ms,
            effective_expires_at_ms,
            stored_ack_token,
        )) = existing
        {
            if !ct_str_eq(&stored_ack_token, presented_ack_token) {
                return Err(StorageError::InvalidAckToken);
            }
            verify_replica_ack_token(
                presented_ack_token,
                key_ring,
                &self.relay_id,
                mailbox_handle,
                delivery_id,
                &payload_sha256_hex,
            )
            .map_err(|_| StorageError::InvalidAckToken)?;

            tx.execute(
                "DELETE FROM envelopes WHERE mailbox_handle = ?1 AND delivery_id = ?2",
                params![mailbox_handle, delivery_id],
            )?;

            let exp_u64 = effective_expires_at_ms.max(0) as u64;
            if exp_u64 > now_ms {
                tx.execute(
                    "INSERT INTO tombstones (
                        mailbox_handle,
                        delivery_id,
                        payload_sha256_hex,
                        accepted_at_ms,
                        original_expires_at_ms,
                        acked_at_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                    ON CONFLICT(mailbox_handle, delivery_id) DO NOTHING",
                    params![
                        mailbox_handle,
                        delivery_id,
                        &payload_sha256_hex,
                        accepted_at_ms,
                        effective_expires_at_ms,
                        now_i64,
                    ],
                )?;
            }

            tx.commit()?;
            return Ok(AckReceiptOutcome {
                status: ReceiptStatus::Cleaned,
                tombstone_until_ms: exp_u64,
            });
        }

        // 2) 检查防复活墓碑表（支持合法 ack_token 的幂等重复清理）
        let tomb: Option<(String, i64)> = tx
            .query_row(
                "SELECT payload_sha256_hex, original_expires_at_ms
                 FROM tombstones
                 WHERE mailbox_handle = ?1 AND delivery_id = ?2",
                params![mailbox_handle, delivery_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        if let Some((payload_sha256_hex, original_expires_at_ms)) = tomb {
            verify_replica_ack_token(
                presented_ack_token,
                key_ring,
                &self.relay_id,
                mailbox_handle,
                delivery_id,
                &payload_sha256_hex,
            )
            .map_err(|_| StorageError::InvalidAckToken)?;

            tx.commit()?;
            return Ok(AckReceiptOutcome {
                status: ReceiptStatus::AlreadyCleaned,
                tombstone_until_ms: original_expires_at_ms.max(0) as u64,
            });
        }

        // 3) 既无活动副本也无墓碑（例如跨节点/伪造/错投递 ID 凭据）：一律 403 拒绝。
        Err(StorageError::InvalidAckToken)
    }

    /// 扫描清理已到期信封、已到期墓碑与已到期吊销条目，并计算本次回收滞后毫秒数。
    pub fn reclaim_expired(&self, now_ms: u64) -> Result<ReclaimReport, StorageError> {
        let now_i64 = u64_to_i64(now_ms);
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let oldest_expired: Option<i64> = tx
            .query_row(
                "SELECT MIN(effective_expires_at_ms)
                 FROM envelopes
                 WHERE effective_expires_at_ms <= ?1",
                params![now_i64],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        let lag_ms = oldest_expired
            .map(|ts| now_ms.saturating_sub(ts.max(0) as u64))
            .unwrap_or(0);

        let envelopes_deleted = tx.execute(
            "DELETE FROM envelopes WHERE effective_expires_at_ms <= ?1",
            params![now_i64],
        )? as u64;

        let tombstones_deleted = tx.execute(
            "DELETE FROM tombstones WHERE original_expires_at_ms <= ?1",
            params![now_i64],
        )? as u64;

        let revoked_tokens_deleted = tx.execute(
            "DELETE FROM revoked_tokens WHERE expires_at_ms <= ?1",
            params![now_i64],
        )? as u64;

        tx.commit()?;

        Ok(ReclaimReport {
            envelopes_deleted,
            tombstones_deleted,
            revoked_tokens_deleted,
            lag_ms,
        })
    }

    /// 持久化吊销能力令牌（重启后仍保持生效，直至原到期时间回收）。
    pub fn revoke_token(&self, entry: &RevocationEntry) -> Result<(), StorageError> {
        let reason_json = serde_json::to_string(&entry.reason)
            .unwrap_or_else(|_| "\"manual_revoke\"".to_string());
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "INSERT INTO revoked_tokens (
                token_id, mailbox_handle, revoked_at_ms, expires_at_ms, reason
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(token_id) DO UPDATE SET
                revoked_at_ms = excluded.revoked_at_ms,
                expires_at_ms = excluded.expires_at_ms,
                reason = excluded.reason",
            params![
                &entry.token_id,
                &entry.mailbox_handle,
                u64_to_i64(entry.revoked_at_ms),
                u64_to_i64(entry.expires_at_ms),
                reason_json,
            ],
        )?;
        Ok(())
    }

    /// 查询令牌是否处于持久吊销表中。
    pub fn is_token_revoked(&self, token_id: &str) -> Result<bool, StorageError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM revoked_tokens WHERE token_id = ?1",
                params![token_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// 持久化提升某信箱某权限域的最低有效密钥版本号（支持单信箱精细令牌轮换）。
    pub fn rotate_mailbox_min_key_version(
        &self,
        mailbox_handle: &str,
        scope: &str,
        min_key_version: u32,
        now_ms: u64,
    ) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "INSERT INTO mailbox_token_versions (mailbox_handle, scope, min_version, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(mailbox_handle, scope) DO UPDATE SET
                min_version = MAX(mailbox_token_versions.min_version, excluded.min_version),
                updated_at_ms = excluded.updated_at_ms",
            params![
                mailbox_handle,
                scope,
                i64::from(min_key_version),
                u64_to_i64(now_ms),
            ],
        )?;
        Ok(())
    }

    /// 读取某信箱某权限域的最低有效密钥版本（综合通配 `*` 与具体域取最大值）。
    pub fn min_mailbox_key_version(
        &self,
        mailbox_handle: &str,
        scope: &str,
    ) -> Result<u32, StorageError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ver: Option<i64> = conn
            .query_row(
                "SELECT MAX(min_version)
                 FROM mailbox_token_versions
                 WHERE mailbox_handle = ?1 AND (scope = ?2 OR scope = '*')",
                params![mailbox_handle, scope],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(ver.unwrap_or(0).max(0) as u32)
    }

    /// 显式绑定或校验信箱所属单活动设备（防止另一设备借用同一信箱的清理或读取权限）。
    pub fn bind_mailbox_device(
        &self,
        mailbox_handle: &str,
        device_id: &str,
        now_ms: u64,
    ) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute(
            "INSERT INTO mailbox_owner_devices (mailbox_handle, device_id, bound_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(mailbox_handle) DO UPDATE SET
                device_id = excluded.device_id,
                bound_at_ms = excluded.bound_at_ms",
            params![mailbox_handle, device_id, u64_to_i64(now_ms)],
        )?;
        Ok(())
    }

    /// 校验读/清理请求的 `device_id` 与该信箱绑定设备一致；若尚未绑定则在首次合法访问时持久化绑定。
    pub fn verify_or_bind_mailbox_device(
        &self,
        mailbox_handle: &str,
        device_id: &str,
        now_ms: u64,
    ) -> Result<(), StorageError> {
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT device_id FROM mailbox_owner_devices WHERE mailbox_handle = ?1",
                params![mailbox_handle],
                |row| row.get(0),
            )
            .optional()?;

        match existing {
            Some(bound) if bound != device_id => return Err(StorageError::WrongDeviceBinding),
            Some(_) => {}
            None => {
                tx.execute(
                    "INSERT INTO mailbox_owner_devices (mailbox_handle, device_id, bound_at_ms)
                     VALUES (?1, ?2, ?3)",
                    params![mailbox_handle, device_id, u64_to_i64(now_ms)],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 生成供 `/v1/health` 暴露的纯脱敏聚合统计。
    pub fn health_snapshot(&self, now_ms: u64) -> Result<StorageHealthSnapshot, StorageError> {
        let now_i64 = u64_to_i64(now_ms);
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let (queued_envelopes, queued_bytes, oldest_accepted): (i64, i64, Option<i64>) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(payload_len), 0), MIN(accepted_at_ms)
                 FROM envelopes
                 WHERE effective_expires_at_ms > ?1",
                params![now_i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;

        let oldest_expired: Option<i64> = conn
            .query_row(
                "SELECT MIN(effective_expires_at_ms)
                 FROM envelopes
                 WHERE effective_expires_at_ms <= ?1",
                params![now_i64],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        let active_tombstones: i64 = conn.query_row(
            "SELECT COUNT(*) FROM tombstones WHERE original_expires_at_ms > ?1",
            params![now_i64],
            |row| row.get(0),
        )?;

        let queued_envelopes_u64 = queued_envelopes.max(0) as u64;
        let queued_bytes_u64 = queued_bytes.max(0) as u64;
        let oldest_envelope_age_ms =
            oldest_accepted.map(|ts| now_ms.saturating_sub(ts.max(0) as u64));
        let pending_reclaim_lag_ms = oldest_expired
            .map(|ts| now_ms.saturating_sub(ts.max(0) as u64))
            .unwrap_or(0);
        let quota_high_watermark_active = queued_bytes_u64 >= self.limits.max_total_storage_bytes
            || (queued_envelopes_u64 as usize) >= self.limits.max_total_envelopes;

        Ok(StorageHealthSnapshot {
            queued_envelopes: queued_envelopes_u64,
            queued_bytes: queued_bytes_u64,
            oldest_envelope_age_ms,
            pending_reclaim_lag_ms,
            active_tombstones: active_tombstones.max(0) as u64,
            quota_high_watermark_active,
        })
    }

    /// 执行 SQLite WAL TRUNCATE checkpoint（供优雅停机与回滚前落盘）。
    pub fn checkpoint_wal(&self) -> Result<(), StorageError> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }

    /// 辅助构造默认吊销条目（用于测试或内部吊销调用）。
    pub fn make_revocation_entry(
        token_id: impl Into<String>,
        mailbox_handle: impl Into<String>,
        revoked_at_ms: u64,
        expires_at_ms: u64,
        reason: RevocationReason,
    ) -> RevocationEntry {
        RevocationEntry {
            token_id: token_id.into(),
            mailbox_handle: mailbox_handle.into(),
            revoked_at_ms,
            expires_at_ms,
            reason,
        }
    }
}

impl RevocationLookup for RelayStorage {
    fn is_revoked(&self, token_id: &str) -> bool {
        // 查询失败时按故障关闭（fail-closed）处理，绝不放行。
        self.is_token_revoked(token_id).unwrap_or(true)
    }
}

fn configure_connection(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = FULL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        PRAGMA secure_delete = ON;
        PRAGMA temp_store = MEMORY;
        PRAGMA wal_autocheckpoint = 1000;
        ",
    )?;
    Ok(())
}

fn init_schema(conn: &Connection, relay_id: &str) -> Result<(), StorageError> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS envelopes (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            mailbox_handle TEXT NOT NULL,
            delivery_id TEXT NOT NULL,
            version INTEGER NOT NULL,
            payload_sha256_hex TEXT NOT NULL,
            payload_len INTEGER NOT NULL,
            ciphertext BLOB NOT NULL,
            accepted_at_ms INTEGER NOT NULL,
            effective_expires_at_ms INTEGER NOT NULL,
            ack_token TEXT NOT NULL,
            UNIQUE(mailbox_handle, delivery_id)
        );

        CREATE INDEX IF NOT EXISTS idx_envelopes_mailbox_seq
            ON envelopes(mailbox_handle, seq);

        CREATE INDEX IF NOT EXISTS idx_envelopes_expires
            ON envelopes(effective_expires_at_ms);

        CREATE TABLE IF NOT EXISTS tombstones (
            mailbox_handle TEXT NOT NULL,
            delivery_id TEXT NOT NULL,
            payload_sha256_hex TEXT NOT NULL,
            accepted_at_ms INTEGER NOT NULL,
            original_expires_at_ms INTEGER NOT NULL,
            acked_at_ms INTEGER NOT NULL,
            PRIMARY KEY (mailbox_handle, delivery_id)
        );

        CREATE INDEX IF NOT EXISTS idx_tombstones_expires
            ON tombstones(original_expires_at_ms);

        CREATE TABLE IF NOT EXISTS revoked_tokens (
            token_id TEXT PRIMARY KEY,
            mailbox_handle TEXT NOT NULL,
            revoked_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            reason TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_revoked_tokens_expires
            ON revoked_tokens(expires_at_ms);

        CREATE TABLE IF NOT EXISTS mailbox_token_versions (
            mailbox_handle TEXT NOT NULL,
            scope TEXT NOT NULL,
            min_version INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (mailbox_handle, scope)
        );

        CREATE TABLE IF NOT EXISTS mailbox_owner_devices (
            mailbox_handle TEXT PRIMARY KEY,
            device_id TEXT NOT NULL,
            bound_at_ms INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS invite_mailbox_usage (
            mailbox_handle TEXT NOT NULL,
            token_id TEXT NOT NULL,
            write_count INTEGER NOT NULL,
            PRIMARY KEY (mailbox_handle, token_id)
        );
        ",
    )?;

    let stored_relay_id: Option<String> = conn
        .query_row(
            "SELECT value FROM relay_meta WHERE key = 'relay_id'",
            [],
            |row| row.get(0),
        )
        .optional()?;

    match stored_relay_id {
        Some(existing) if existing != relay_id => {
            return Err(StorageError::RelayIdMismatch {
                expected: relay_id.to_string(),
                actual: existing,
            });
        }
        None => {
            conn.execute(
                "INSERT INTO relay_meta (key, value) VALUES ('relay_id', ?1)",
                params![relay_id],
            )?;
            conn.execute(
                "INSERT OR REPLACE INTO relay_meta (key, value) VALUES ('schema_version', ?1)",
                params![CURRENT_SCHEMA_VERSION.to_string()],
            )?;
        }
        Some(_) => {}
    }

    Ok(())
}

fn u64_to_i64(val: u64) -> i64 {
    i64::try_from(val).unwrap_or(i64::MAX)
}

fn ct_str_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
