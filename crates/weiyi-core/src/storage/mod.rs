//! SQLCipher 加密存储层、主密钥提供者抽象与 OpenChat 完整业务 Schema。
//!
//! 关键工程不变量：
//! 1. 强制校验 `PRAGMA cipher_version` 非空，绝不静默降级为明文 SQLite；
//! 2. OpenMLS 状态表与 OpenChat 业务表处于同一 SQLCipher 连接，共享 `BEGIN IMMEDIATE` 原子事务；
//! 3. 严格限定首版范围（单聊 + 最多 20 人群聊），绝无朋友圈、媒体附件或已读回执表。

pub mod mls_storage;

use std::path::Path;

use rand::RngCore;
use rusqlite::{Connection, OpenFlags};
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::error::{CoreError, CoreResult};

/// 32 字节（256-bit）SQLCipher 独立随机数据密钥，离开作用域自动清零。
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SqlCipherKey([u8; 32]);

impl SqlCipherKey {
    /// 生成密码学安全的 32 字节随机数据密钥。
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// 从精确 32 字节切片构造密钥。
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// 从 64 位十六进制字符串构造密钥。
    pub fn from_hex(hex_str: &str) -> CoreResult<Self> {
        let raw = hex::decode(hex_str.trim())
            .map_err(|e| CoreError::WrongDatabaseKey(format!("密钥十六进制格式非法: {e}")))?;
        if raw.len() != 32 {
            return Err(CoreError::WrongDatabaseKey(format!(
                "数据密钥长度必须为 32 字节，实际为 {} 字节",
                raw.len()
            )));
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        Ok(Self(out))
    }

    /// 以只读引用方式访问原始字节（严禁写入日志）。
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// 导出 64 位小写 hex（仅供测试/密钥包裹层使用，严禁输出日志）。
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    /// 转换为 SQLCipher Raw Key `PRAGMA key` 语句。
    pub(crate) fn to_sqlcipher_pragma(&self) -> String {
        let mut hex_key = hex::encode(self.0);
        let stmt = format!("PRAGMA key = \"x'{hex_key}'\";");
        hex_key.zeroize();
        stmt
    }
}

impl std::fmt::Debug for SqlCipherKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SqlCipherKey([REDACTED])")
    }
}

/// 系统主密钥硬件保护级别（由 Android KeystoreBridge 上报）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeystoreSecurityLevel {
    /// 独立安全芯片 StrongBox。
    StrongBox,
    /// 可信执行环境 TEE。
    Tee,
    /// 软件 Keystore（必须显式记录，不可静默伪装为硬件保护）。
    Software,
    /// 本地测试环境注入的密钥提供者（仅测试/桌面开发使用）。
    TestMemory,
}

/// 主密钥提供者抽象：生产环境由 Android Keystore 包裹/解包 32 字节随机数据密钥。
///
/// 当系统检测到无安全锁屏（`isDeviceSecure == false`）时，必须返回
/// `CoreError::KeystoreUnavailable`，严禁静默降级为明文或弱固定密钥。
pub trait MasterKeyProvider: Send + Sync {
    /// 获取或解包用于打开 SQLCipher 的 32 字节独立随机数据密钥。
    fn load_database_key(&self) -> CoreResult<SqlCipherKey>;

    /// 返回当前密钥保护硬件级别。
    fn security_level(&self) -> KeystoreSecurityLevel;
}

/// 内存静态密钥提供者（用于集成测试与 FFI 初始化解包后的临时载体）。
#[derive(Debug, Clone)]
pub struct StaticMasterKeyProvider {
    key: SqlCipherKey,
    level: KeystoreSecurityLevel,
}

impl StaticMasterKeyProvider {
    pub fn new(key: SqlCipherKey, level: KeystoreSecurityLevel) -> Self {
        Self { key, level }
    }
}

impl MasterKeyProvider for StaticMasterKeyProvider {
    fn load_database_key(&self) -> CoreResult<SqlCipherKey> {
        Ok(self.key.clone())
    }

    fn security_level(&self) -> KeystoreSecurityLevel {
        self.level
    }
}

/// 可控故障注入点：仅供自动化崩溃与空间不足测试（T02 / T05）验证原子事务与幂等恢复。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failpoint {
    /// 正常执行，不注入故障。
    None,
    /// 接收侧：OpenMLS 解密并写入状态后、SQLCipher `COMMIT` 之前中止（验证原子回滚）。
    BeforeCommit,
    /// 接收侧：SQLCipher `COMMIT` 之后、发送驿站 ACK 之前中止（验证重启幂等去重并补发 ACK/回执）。
    AfterCommitBeforeAck,
    /// 发送侧：本地事务完成加密与 Outbox 持久化之后、外投驿站之前中止（验证重启不重复推进 MLS 状态）。
    AfterEncryptBeforeSend,
    /// 模拟磁盘空间不足（触发 `StorageFull`，绝不发送成功回执）。
    SimulateStorageFull,
}

/// 初始化全部 OpenChat 业务表（位于 SQLCipher 加密库内部，与 OpenMLS 表同库同事务）。
pub fn init_business_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS identity (
            id                  INTEGER PRIMARY KEY CHECK (id = 1),
            identity_id         TEXT NOT NULL,
            device_id           TEXT NOT NULL,
            display_name        TEXT NOT NULL,
            ed25519_secret_hex  TEXT NOT NULL,
            ed25519_pubkey_b64  TEXT NOT NULL,
            contact_hpke_secret_hex TEXT,
            contact_hpke_pubkey_b64 TEXT,
            identity_fingerprint TEXT NOT NULL,
            route_version       INTEGER NOT NULL DEFAULT 1,
            created_at_ms       INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS devices (
            device_id           TEXT PRIMARY KEY,
            identity_id         TEXT NOT NULL,
            mls_sig_pubkey_b64  TEXT NOT NULL,
            platform            TEXT NOT NULL,
            created_at_ms       INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS local_relays (
            relay_id                  TEXT PRIMARY KEY,
            base_url                  TEXT NOT NULL,
            mailbox_handle            TEXT NOT NULL,
            read_token                TEXT NOT NULL,
            ack_token                 TEXT NOT NULL,
            contact_write_token       TEXT NOT NULL,
            group_write_token         TEXT,
            group_receipt_write_token TEXT,
            priority                  INTEGER NOT NULL DEFAULT 0,
            is_default_recommended    INTEGER NOT NULL DEFAULT 0,
            enabled                   INTEGER NOT NULL DEFAULT 1,
            last_healthy              INTEGER,
            last_checked_ms           INTEGER,
            last_error                TEXT
        );

        CREATE TABLE IF NOT EXISTS invite_grants (
            relay_id TEXT NOT NULL,
            base_url TEXT NOT NULL,
            mailbox_handle TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            grant_json TEXT,
            PRIMARY KEY(relay_id, mailbox_handle)
        );
        CREATE TABLE IF NOT EXISTS temp_invite_mailboxes (
            invite_id       TEXT PRIMARY KEY,
            relay_id        TEXT NOT NULL,
            base_url        TEXT NOT NULL,
            mailbox_handle  TEXT NOT NULL,
            read_token      TEXT NOT NULL,
            write_token     TEXT NOT NULL,
            ack_token       TEXT NOT NULL,
            expires_at_ms   INTEGER NOT NULL,
            consumed        INTEGER NOT NULL DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS inbox_cursors (
            relay_id        TEXT NOT NULL,
            mailbox_handle  TEXT NOT NULL,
            cursor          INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (relay_id, mailbox_handle)
        );

        CREATE TABLE IF NOT EXISTS contacts (
            identity_id             TEXT PRIMARY KEY,
            device_id               TEXT NOT NULL,
            display_name            TEXT NOT NULL,
            identity_pubkey_b64     TEXT NOT NULL,
            identity_fingerprint    TEXT NOT NULL,
            trust_state             TEXT NOT NULL,
            pending_new_pubkey_b64  TEXT,
            pending_new_fingerprint TEXT,
            direct_conversation_id  TEXT,
            created_at_ms           INTEGER NOT NULL,
            updated_at_ms           INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS conversations (
            conversation_id                TEXT PRIMARY KEY,
            kind                           TEXT NOT NULL,
            title                          TEXT NOT NULL,
            peer_identity_id               TEXT,
            group_id                       TEXT,
            mls_group_id_b64               TEXT NOT NULL,
            current_epoch                  INTEGER NOT NULL DEFAULT 0,
            unread_count                   INTEGER NOT NULL DEFAULT 0,
            last_message_preview           TEXT NOT NULL DEFAULT '',
            last_sender_name               TEXT NOT NULL DEFAULT '',
            last_activity_ms               INTEGER NOT NULL DEFAULT 0,
            membership_change_unconfirmed  INTEGER NOT NULL DEFAULT 0,
            needs_reinvite                 INTEGER NOT NULL DEFAULT 0,
            created_at_ms                  INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_conversations_activity
            ON conversations(last_activity_ms DESC);

        CREATE TABLE IF NOT EXISTS messages (
            seq                 INTEGER PRIMARY KEY AUTOINCREMENT,
            message_id          TEXT UNIQUE NOT NULL,
            conversation_id     TEXT NOT NULL,
            conversation_kind   TEXT NOT NULL,
            sender_identity_id  TEXT NOT NULL,
            sender_device_id    TEXT NOT NULL,
            sender_display_name TEXT NOT NULL,
            is_outgoing         INTEGER NOT NULL,
            is_system           INTEGER NOT NULL DEFAULT 0,
            epoch               INTEGER NOT NULL,
            body                TEXT NOT NULL,
            delivery_state      TEXT NOT NULL,
            expires_at_ms       INTEGER NOT NULL,
            created_at_ms       INTEGER NOT NULL,
            updated_at_ms       INTEGER NOT NULL,
            deleted_locally     INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_messages_conv_seq
            ON messages(conversation_id, deleted_locally, seq DESC);
        CREATE INDEX IF NOT EXISTS idx_messages_state_exp
            ON messages(delivery_state, expires_at_ms);

        CREATE TABLE IF NOT EXISTS recipient_snapshots (
            message_id      TEXT NOT NULL,
            device_id       TEXT NOT NULL,
            conversation_id TEXT NOT NULL,
            identity_id     TEXT NOT NULL,
            epoch           INTEGER NOT NULL,
            state           TEXT NOT NULL,
            frozen_at_ms    INTEGER NOT NULL,
            updated_at_ms   INTEGER NOT NULL,
            PRIMARY KEY (message_id, device_id)
        );
        CREATE INDEX IF NOT EXISTS idx_snapshots_msg
            ON recipient_snapshots(message_id);

        CREATE TABLE IF NOT EXISTS outbox (
            outbox_id             TEXT PRIMARY KEY,
            delivery_id           TEXT NOT NULL,
            message_id            TEXT,
            conversation_id       TEXT NOT NULL,
            frame_kind            TEXT NOT NULL,
            target_identity_id    TEXT,
            target_device_id      TEXT NOT NULL,
            relay_id              TEXT NOT NULL,
            relay_base_url        TEXT NOT NULL,
            mailbox_handle        TEXT NOT NULL,
            write_token           TEXT NOT NULL,
            is_receipt_route      INTEGER NOT NULL DEFAULT 0,
            ciphertext_blob       BLOB NOT NULL,
            expires_at_ms         INTEGER NOT NULL,
            status                TEXT NOT NULL,
            attempts              INTEGER NOT NULL DEFAULT 0,
            accepted_at_ms        INTEGER,
            effective_expires_at_ms INTEGER,
            last_error            TEXT,
            created_at_ms         INTEGER NOT NULL,
            updated_at_ms         INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_outbox_status
            ON outbox(status, expires_at_ms);
        CREATE INDEX IF NOT EXISTS idx_outbox_msg
            ON outbox(message_id);

        CREATE TABLE IF NOT EXISTS inbox_dedup (
            delivery_id     TEXT PRIMARY KEY,
            mailbox_handle  TEXT NOT NULL,
            payload_sha256  TEXT NOT NULL,
            conversation_id TEXT,
            message_id      TEXT,
            committed_at_ms INTEGER NOT NULL,
            expires_at_ms   INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_inbox_dedup_sha
            ON inbox_dedup(payload_sha256);

        CREATE TABLE IF NOT EXISTS replica_receipts (
            relay_id       TEXT NOT NULL,
            mailbox_handle TEXT NOT NULL,
            delivery_id    TEXT NOT NULL,
            relay_base_url TEXT NOT NULL,
            ack_token      TEXT NOT NULL,
            ack_bearer     TEXT NOT NULL,
            status         TEXT NOT NULL,
            attempts       INTEGER NOT NULL DEFAULT 0,
            updated_at_ms  INTEGER NOT NULL,
            PRIMARY KEY (relay_id, mailbox_handle, delivery_id)
        );

        CREATE TABLE IF NOT EXISTS groups (
            group_id           TEXT PRIMARY KEY,
            conversation_id    TEXT UNIQUE NOT NULL,
            group_name         TEXT NOT NULL,
            owner_identity_id  TEXT NOT NULL,
            owner_device_id    TEXT NOT NULL,
            current_epoch      INTEGER NOT NULL DEFAULT 0,
            local_member_state TEXT NOT NULL,
            needs_reinvite     INTEGER NOT NULL DEFAULT 0,
            created_at_ms      INTEGER NOT NULL,
            updated_at_ms      INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS group_members (
            group_id             TEXT NOT NULL,
            identity_id          TEXT NOT NULL,
            device_id            TEXT NOT NULL,
            display_name         TEXT NOT NULL,
            identity_pubkey_b64  TEXT NOT NULL,
            role                 TEXT NOT NULL,
            state                TEXT NOT NULL,
            joined_epoch         INTEGER NOT NULL DEFAULT 0,
            updated_at_ms        INTEGER NOT NULL,
            PRIMARY KEY (group_id, identity_id)
        );

        CREATE TABLE IF NOT EXISTS invites (
            invite_id          TEXT PRIMARY KEY,
            kind               TEXT NOT NULL,
            group_id           TEXT,
            peer_identity_id   TEXT,
            peer_device_id     TEXT,
            peer_display_name  TEXT,
            peer_pubkey_b64    TEXT,
            payload_json       TEXT NOT NULL,
            state              TEXT NOT NULL,
            created_at_ms      INTEGER NOT NULL,
            expires_at_ms      INTEGER NOT NULL,
            updated_at_ms      INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_invites_group_state
            ON invites(group_id, kind, state);

        CREATE TABLE IF NOT EXISTS epoch_commits (
            group_id             TEXT NOT NULL,
            new_epoch            INTEGER NOT NULL,
            commit_id            TEXT NOT NULL,
            previous_epoch       INTEGER NOT NULL,
            change_kind          TEXT NOT NULL,
            affected_identity_id TEXT,
            committed_at_ms      INTEGER NOT NULL,
            PRIMARY KEY (group_id, new_epoch)
        );

        CREATE TABLE IF NOT EXISTS pending_group_ops (
            op_seq              INTEGER PRIMARY KEY AUTOINCREMENT,
            group_id            TEXT NOT NULL,
            op_kind             TEXT NOT NULL,
            target_identity_id  TEXT NOT NULL,
            target_device_id    TEXT NOT NULL,
            payload_json        TEXT NOT NULL,
            state               TEXT NOT NULL,
            created_at_ms       INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_pending_group_ops
            ON pending_group_ops(group_id, state, op_seq ASC);

        CREATE TABLE IF NOT EXISTS signed_relay_routes (
            owner_identity_id TEXT NOT NULL,
            owner_device_id   TEXT NOT NULL,
            route_kind        TEXT NOT NULL,
            route_version     INTEGER NOT NULL,
            expires_at_ms     INTEGER NOT NULL,
            signed_route_json TEXT NOT NULL,
            updated_at_ms     INTEGER NOT NULL,
            PRIMARY KEY (owner_identity_id, owner_device_id, route_kind)
        );

        CREATE TABLE IF NOT EXISTS future_epoch_buffer (
            buf_id          INTEGER PRIMARY KEY AUTOINCREMENT,
            group_id        TEXT NOT NULL,
            target_epoch    INTEGER NOT NULL,
            frame_kind      TEXT NOT NULL,
            delivery_id     TEXT NOT NULL,
            container_json  TEXT NOT NULL,
            received_at_ms  INTEGER NOT NULL,
            expires_at_ms   INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_future_epoch_group
            ON future_epoch_buffer(group_id, target_epoch ASC, buf_id ASC);

        CREATE TABLE IF NOT EXISTS drafts (
            conversation_id TEXT PRIMARY KEY,
            body            TEXT NOT NULL,
            updated_at_ms   INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS privacy_settings (
            id                        INTEGER PRIMARY KEY CHECK (id = 1),
            screenshot_shield_enabled INTEGER NOT NULL DEFAULT 1,
            hide_notification_preview INTEGER NOT NULL DEFAULT 1
        );
        INSERT OR IGNORE INTO privacy_settings (id, screenshot_shield_enabled, hide_notification_preview)
        VALUES (1, 1, 1);",
    )?;

    // v1 databases predate the contact HPKE keypair.  Keep the migration
    // nullable so opening an old SQLCipher file is safe; core fills it once
    // inside the encrypted database on first identity load.
    let mut columns = Vec::new();
    let mut stmt = conn.prepare("PRAGMA table_info(identity)")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for row in rows {
        columns.push(row?);
    }
    if !columns.iter().any(|c| c == "contact_hpke_secret_hex") {
        conn.execute(
            "ALTER TABLE identity ADD COLUMN contact_hpke_secret_hex TEXT",
            [],
        )?;
    }
    if !columns.iter().any(|c| c == "contact_hpke_pubkey_b64") {
        conn.execute(
            "ALTER TABLE identity ADD COLUMN contact_hpke_pubkey_b64 TEXT",
            [],
        )?;
    }
    Ok(())
}

/// SQLCipher 加密数据库封装。
pub struct SqlCipherDb {
    conn: Connection,
    cipher_version: String,
    security_level: KeystoreSecurityLevel,
}

impl SqlCipherDb {
    /// 通过 `MasterKeyProvider` 打开（或首次创建）SQLCipher 加密数据库并初始化全部核心表。
    pub fn open(path: impl AsRef<Path>, key_provider: &dyn MasterKeyProvider) -> CoreResult<Self> {
        let key = key_provider.load_database_key()?;
        let level = key_provider.security_level();
        Self::open_with_key(path, &key, level)
    }

    /// 使用指定 32 字节密钥打开 SQLCipher 加密数据库。
    pub fn open_with_key(
        path: impl AsRef<Path>,
        key: &SqlCipherKey,
        security_level: KeystoreSecurityLevel,
    ) -> CoreResult<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags)?;

        // 1. 强制确认底层链接的是真实 SQLCipher（非普通明文 SQLite）。
        let cipher_version: Option<String> = conn
            .query_row("PRAGMA cipher_version;", [], |row| row.get(0))
            .ok();
        let cipher_version = match cipher_version {
            Some(v) if !v.trim().is_empty() => v,
            _ => {
                return Err(CoreError::SqlCipherUnavailable(
                    "PRAGMA cipher_version 返回空，底层未启用真实 SQLCipher 加密扩展".into(),
                ));
            }
        };

        // 2. 注入 32 字节原始随机密钥（保留完整 256-bit 熵）。
        let mut pragma_key = key.to_sqlcipher_pragma();
        let key_exec = conn.execute_batch(&pragma_key);
        pragma_key.zeroize();
        key_exec.map_err(|e| CoreError::WrongDatabaseKey(e.to_string()))?;

        // 3. 立即校验密钥是否正确（若文件已存在且密钥错误，此处必报 SQLITE_NOTADB）。
        let verify_res: Result<i64, _> =
            conn.query_row("SELECT count(*) FROM sqlite_master;", [], |r| r.get(0));
        if let Err(err) = verify_res {
            return Err(CoreError::WrongDatabaseKey(format!(
                "SQLCipher 解密头校验失败（密钥错误或文件非加密库）: {err}"
            )));
        }

        // 4. 开启 WAL、强持久化同步、外键约束及安全删除（覆写释放页防止残留）。
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 5000;",
        )?;

        // 5. 初始化 OpenMLS 表与 OpenChat 完整业务表（同库同事务边界）。
        mls_storage::init_mls_schema(&conn)?;
        init_business_schema(&conn)?;

        Ok(Self {
            conn,
            cipher_version,
            security_level,
        })
    }

    /// 返回实际链接的 SQLCipher 版本号（供审计与自检）。
    pub fn cipher_version(&self) -> &str {
        &self.cipher_version
    }

    /// 返回主密钥安全级别。
    pub fn security_level(&self) -> KeystoreSecurityLevel {
        self.security_level
    }

    /// 访问底层数据库连接。
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// 可变访问底层数据库连接（用于显式 `transaction_with_behavior`）。
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// 执行 WAL TRUNCATE checkpoint 并关闭连接（同时释放 Windows 文件句柄锁）。
    pub fn close(self) -> CoreResult<()> {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        self.conn.close().map_err(|(_, err)| CoreError::Db(err))
    }
}
