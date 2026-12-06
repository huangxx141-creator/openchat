//! 将 OpenMLS `StorageProvider<CURRENT_VERSION>` 桥接到同一 SQLCipher 连接。
//!
//! 关键工程保证：
//! `SqlCipherMlsStorage<'a>` 借用 `&'a rusqlite::Connection`，因此调用方可以在
//! `rusqlite::Transaction`（`BEGIN IMMEDIATE`）内构造 `WeiYiMlsProvider`，使
//! OpenMLS 组状态推进与 `messages` / `outbox` / `inbox_dedup` / `recipient_snapshots`
//! 等业务表写入严格落入**同一个 SQLCipher 原子事务**。

use openmls_traits::storage::{CURRENT_VERSION, Entity, Key, StorageProvider, traits};
use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

/// OpenMLS SQLCipher 存储桥接错误。
#[derive(Debug, Error)]
pub enum MlsStorageError {
    #[error("SQLCipher 执行失败: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("OpenMLS 状态序列化失败: {0}")]
    Serialize(String),

    #[error("OpenMLS 状态反序列化失败: {0}")]
    Deserialize(String),
}

/// 初始化 OpenMLS 所需的加密数据表（与业务表位于同一 SQLCipher 库内）。
pub fn init_mls_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS mls_kv (
            ns TEXT NOT NULL,
            k  BLOB NOT NULL,
            v  BLOB NOT NULL,
            PRIMARY KEY (ns, k)
        );
        CREATE TABLE IF NOT EXISTS mls_own_leaf_nodes (
            seq      INTEGER PRIMARY KEY AUTOINCREMENT,
            group_id BLOB NOT NULL,
            leaf     BLOB NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_mls_own_leaf_group
            ON mls_own_leaf_nodes(group_id, seq);
        CREATE TABLE IF NOT EXISTS mls_proposals (
            group_id     BLOB NOT NULL,
            proposal_ref BLOB NOT NULL,
            proposal     BLOB NOT NULL,
            seq          INTEGER NOT NULL,
            PRIMARY KEY (group_id, proposal_ref)
        );
        CREATE INDEX IF NOT EXISTS idx_mls_proposals_group_seq
            ON mls_proposals(group_id, seq);
        CREATE TABLE IF NOT EXISTS mls_epoch_key_pairs (
            group_id   BLOB NOT NULL,
            epoch_key  BLOB NOT NULL,
            leaf_index INTEGER NOT NULL,
            key_pairs  BLOB NOT NULL,
            PRIMARY KEY (group_id, epoch_key, leaf_index)
        );",
    )
}

/// 基于借用 SQLCipher `Connection` 的 OpenMLS `StorageProvider` 实现。
pub struct SqlCipherMlsStorage<'a> {
    conn: &'a Connection,
}

impl<'a> SqlCipherMlsStorage<'a> {
    /// 绑定一个已打开（且可处于活动事务中）的 SQLCipher 连接。
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    fn enc_key<K: Key<CURRENT_VERSION>>(k: &K) -> Result<Vec<u8>, MlsStorageError> {
        serde_json::to_vec(k).map_err(|e| MlsStorageError::Serialize(e.to_string()))
    }

    fn enc_val<V: serde::Serialize>(v: &V) -> Result<Vec<u8>, MlsStorageError> {
        serde_json::to_vec(v).map_err(|e| MlsStorageError::Serialize(e.to_string()))
    }

    fn dec_val<V: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<V, MlsStorageError> {
        serde_json::from_slice(bytes).map_err(|e| MlsStorageError::Deserialize(e.to_string()))
    }

    fn put_kv<K: Key<CURRENT_VERSION>, V: Entity<CURRENT_VERSION>>(
        &self,
        ns: &str,
        key: &K,
        val: &V,
    ) -> Result<(), MlsStorageError> {
        let k = Self::enc_key(key)?;
        let v = Self::enc_val(val)?;
        self.conn.execute(
            "INSERT INTO mls_kv (ns, k, v) VALUES (?1, ?2, ?3)
             ON CONFLICT(ns, k) DO UPDATE SET v = excluded.v",
            params![ns, k, v],
        )?;
        Ok(())
    }

    fn get_kv<K: Key<CURRENT_VERSION>, V: Entity<CURRENT_VERSION>>(
        &self,
        ns: &str,
        key: &K,
    ) -> Result<Option<V>, MlsStorageError> {
        let k = Self::enc_key(key)?;
        let raw: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT v FROM mls_kv WHERE ns = ?1 AND k = ?2",
                params![ns, k],
                |row| row.get(0),
            )
            .optional()?;
        raw.map(|b| Self::dec_val(&b)).transpose()
    }

    fn del_kv<K: Key<CURRENT_VERSION>>(&self, ns: &str, key: &K) -> Result<(), MlsStorageError> {
        let k = Self::enc_key(key)?;
        self.conn.execute(
            "DELETE FROM mls_kv WHERE ns = ?1 AND k = ?2",
            params![ns, k],
        )?;
        Ok(())
    }
}

const NS_JOIN_CONFIG: &str = "group_join_config";
const NS_TREE: &str = "group_tree";
const NS_INTERIM_TRANSCRIPT_HASH: &str = "group_interim_transcript_hash";
const NS_GROUP_CONTEXT: &str = "group_context";
const NS_CONFIRMATION_TAG: &str = "group_confirmation_tag";
const NS_GROUP_STATE: &str = "group_state";
const NS_MESSAGE_SECRETS: &str = "group_message_secrets";
const NS_RESUMPTION_PSK: &str = "group_resumption_psk";
const NS_OWN_LEAF_INDEX: &str = "group_own_leaf_index";
const NS_EPOCH_SECRETS: &str = "group_epoch_secrets";
const NS_SIGNATURE_KEY_PAIR: &str = "signature_key_pair";
const NS_ENCRYPTION_KEY_PAIR: &str = "encryption_key_pair";
const NS_KEY_PACKAGE: &str = "key_package";
const NS_PSK: &str = "psk";

impl<'a> StorageProvider<CURRENT_VERSION> for SqlCipherMlsStorage<'a> {
    type Error = MlsStorageError;

    // --- 组状态写入 ---

    fn write_mls_join_config<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        MlsGroupJoinConfig: traits::MlsGroupJoinConfig<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        config: &MlsGroupJoinConfig,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_JOIN_CONFIG, group_id, config)
    }

    fn append_own_leaf_node<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        LeafNode: traits::LeafNode<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        leaf_node: &LeafNode,
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let leaf = Self::enc_val(leaf_node)?;
        self.conn.execute(
            "INSERT INTO mls_own_leaf_nodes (group_id, leaf) VALUES (?1, ?2)",
            params![gid, leaf],
        )?;
        Ok(())
    }

    fn queue_proposal<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ProposalRef: traits::ProposalRef<CURRENT_VERSION>,
        QueuedProposal: traits::QueuedProposal<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        proposal_ref: &ProposalRef,
        proposal: &QueuedProposal,
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let pref = Self::enc_key(proposal_ref)?;
        let pval = Self::enc_val(proposal)?;
        let next_seq: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM mls_proposals WHERE group_id = ?1",
            params![&gid],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO mls_proposals (group_id, proposal_ref, proposal, seq)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(group_id, proposal_ref) DO UPDATE SET proposal = excluded.proposal",
            params![gid, pref, pval, next_seq],
        )?;
        Ok(())
    }

    fn write_tree<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        TreeSync: traits::TreeSync<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        tree: &TreeSync,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_TREE, group_id, tree)
    }

    fn write_interim_transcript_hash<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        InterimTranscriptHash: traits::InterimTranscriptHash<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        interim_transcript_hash: &InterimTranscriptHash,
    ) -> Result<(), Self::Error> {
        self.put_kv(
            NS_INTERIM_TRANSCRIPT_HASH,
            group_id,
            interim_transcript_hash,
        )
    }

    fn write_context<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        GroupContext: traits::GroupContext<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        group_context: &GroupContext,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_GROUP_CONTEXT, group_id, group_context)
    }

    fn write_confirmation_tag<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ConfirmationTag: traits::ConfirmationTag<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        confirmation_tag: &ConfirmationTag,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_CONFIRMATION_TAG, group_id, confirmation_tag)
    }

    fn write_group_state<
        GroupState: traits::GroupState<CURRENT_VERSION>,
        GroupId: traits::GroupId<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        group_state: &GroupState,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_GROUP_STATE, group_id, group_state)
    }

    fn write_message_secrets<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        MessageSecrets: traits::MessageSecrets<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        message_secrets: &MessageSecrets,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_MESSAGE_SECRETS, group_id, message_secrets)
    }

    fn write_resumption_psk_store<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ResumptionPskStore: traits::ResumptionPskStore<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        resumption_psk_store: &ResumptionPskStore,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_RESUMPTION_PSK, group_id, resumption_psk_store)
    }

    fn write_own_leaf_index<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        LeafNodeIndex: traits::LeafNodeIndex<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        own_leaf_index: &LeafNodeIndex,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_OWN_LEAF_INDEX, group_id, own_leaf_index)
    }

    fn write_group_epoch_secrets<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        GroupEpochSecrets: traits::GroupEpochSecrets<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        group_epoch_secrets: &GroupEpochSecrets,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_EPOCH_SECRETS, group_id, group_epoch_secrets)
    }

    // --- 密钥对象写入 ---

    fn write_signature_key_pair<
        SignaturePublicKey: traits::SignaturePublicKey<CURRENT_VERSION>,
        SignatureKeyPair: traits::SignatureKeyPair<CURRENT_VERSION>,
    >(
        &self,
        public_key: &SignaturePublicKey,
        signature_key_pair: &SignatureKeyPair,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_SIGNATURE_KEY_PAIR, public_key, signature_key_pair)
    }

    fn write_encryption_key_pair<
        EncryptionKey: traits::EncryptionKey<CURRENT_VERSION>,
        HpkeKeyPair: traits::HpkeKeyPair<CURRENT_VERSION>,
    >(
        &self,
        public_key: &EncryptionKey,
        key_pair: &HpkeKeyPair,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_ENCRYPTION_KEY_PAIR, public_key, key_pair)
    }

    fn write_encryption_epoch_key_pairs<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        EpochKey: traits::EpochKey<CURRENT_VERSION>,
        HpkeKeyPair: traits::HpkeKeyPair<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        epoch: &EpochKey,
        leaf_index: u32,
        key_pairs: &[HpkeKeyPair],
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let ek = Self::enc_key(epoch)?;
        let val = Self::enc_val(&key_pairs)?;
        self.conn.execute(
            "INSERT INTO mls_epoch_key_pairs (group_id, epoch_key, leaf_index, key_pairs)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(group_id, epoch_key, leaf_index) DO UPDATE SET key_pairs = excluded.key_pairs",
            params![gid, ek, leaf_index, val],
        )?;
        Ok(())
    }

    fn write_key_package<
        HashReference: traits::HashReference<CURRENT_VERSION>,
        KeyPackage: traits::KeyPackage<CURRENT_VERSION>,
    >(
        &self,
        hash_ref: &HashReference,
        key_package: &KeyPackage,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_KEY_PACKAGE, hash_ref, key_package)
    }

    fn write_psk<
        PskId: traits::PskId<CURRENT_VERSION>,
        PskBundle: traits::PskBundle<CURRENT_VERSION>,
    >(
        &self,
        psk_id: &PskId,
        psk: &PskBundle,
    ) -> Result<(), Self::Error> {
        self.put_kv(NS_PSK, psk_id, psk)
    }

    // --- 组状态读取 ---

    fn mls_group_join_config<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        MlsGroupJoinConfig: traits::MlsGroupJoinConfig<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<MlsGroupJoinConfig>, Self::Error> {
        self.get_kv(NS_JOIN_CONFIG, group_id)
    }

    fn own_leaf_nodes<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        LeafNode: traits::LeafNode<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Vec<LeafNode>, Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let mut stmt = self
            .conn
            .prepare("SELECT leaf FROM mls_own_leaf_nodes WHERE group_id = ?1 ORDER BY seq ASC")?;
        let rows = stmt.query_map(params![gid], |row| row.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for item in rows {
            let bytes = item?;
            out.push(Self::dec_val(&bytes)?);
        }
        Ok(out)
    }

    fn queued_proposal_refs<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ProposalRef: traits::ProposalRef<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Vec<ProposalRef>, Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let mut stmt = self.conn.prepare(
            "SELECT proposal_ref FROM mls_proposals WHERE group_id = ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![gid], |row| row.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for item in rows {
            let bytes = item?;
            out.push(Self::dec_val(&bytes)?);
        }
        Ok(out)
    }

    fn queued_proposals<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ProposalRef: traits::ProposalRef<CURRENT_VERSION>,
        QueuedProposal: traits::QueuedProposal<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Vec<(ProposalRef, QueuedProposal)>, Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let mut stmt = self.conn.prepare(
            "SELECT proposal_ref, proposal FROM mls_proposals WHERE group_id = ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![gid], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (pref_bytes, prop_bytes) = item?;
            out.push((Self::dec_val(&pref_bytes)?, Self::dec_val(&prop_bytes)?));
        }
        Ok(out)
    }

    fn tree<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        TreeSync: traits::TreeSync<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<TreeSync>, Self::Error> {
        self.get_kv(NS_TREE, group_id)
    }

    fn group_context<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        GroupContext: traits::GroupContext<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<GroupContext>, Self::Error> {
        self.get_kv(NS_GROUP_CONTEXT, group_id)
    }

    fn interim_transcript_hash<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        InterimTranscriptHash: traits::InterimTranscriptHash<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<InterimTranscriptHash>, Self::Error> {
        self.get_kv(NS_INTERIM_TRANSCRIPT_HASH, group_id)
    }

    fn confirmation_tag<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ConfirmationTag: traits::ConfirmationTag<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<ConfirmationTag>, Self::Error> {
        self.get_kv(NS_CONFIRMATION_TAG, group_id)
    }

    fn group_state<
        GroupState: traits::GroupState<CURRENT_VERSION>,
        GroupId: traits::GroupId<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<GroupState>, Self::Error> {
        self.get_kv(NS_GROUP_STATE, group_id)
    }

    fn message_secrets<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        MessageSecrets: traits::MessageSecrets<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<MessageSecrets>, Self::Error> {
        self.get_kv(NS_MESSAGE_SECRETS, group_id)
    }

    fn resumption_psk_store<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ResumptionPskStore: traits::ResumptionPskStore<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<ResumptionPskStore>, Self::Error> {
        self.get_kv(NS_RESUMPTION_PSK, group_id)
    }

    fn own_leaf_index<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        LeafNodeIndex: traits::LeafNodeIndex<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<LeafNodeIndex>, Self::Error> {
        self.get_kv(NS_OWN_LEAF_INDEX, group_id)
    }

    fn group_epoch_secrets<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        GroupEpochSecrets: traits::GroupEpochSecrets<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<Option<GroupEpochSecrets>, Self::Error> {
        self.get_kv(NS_EPOCH_SECRETS, group_id)
    }

    // --- 密钥对象读取 ---

    fn signature_key_pair<
        SignaturePublicKey: traits::SignaturePublicKey<CURRENT_VERSION>,
        SignatureKeyPair: traits::SignatureKeyPair<CURRENT_VERSION>,
    >(
        &self,
        public_key: &SignaturePublicKey,
    ) -> Result<Option<SignatureKeyPair>, Self::Error> {
        self.get_kv(NS_SIGNATURE_KEY_PAIR, public_key)
    }

    fn encryption_key_pair<
        HpkeKeyPair: traits::HpkeKeyPair<CURRENT_VERSION>,
        EncryptionKey: traits::EncryptionKey<CURRENT_VERSION>,
    >(
        &self,
        public_key: &EncryptionKey,
    ) -> Result<Option<HpkeKeyPair>, Self::Error> {
        self.get_kv(NS_ENCRYPTION_KEY_PAIR, public_key)
    }

    fn encryption_epoch_key_pairs<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        EpochKey: traits::EpochKey<CURRENT_VERSION>,
        HpkeKeyPair: traits::HpkeKeyPair<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        epoch: &EpochKey,
        leaf_index: u32,
    ) -> Result<Vec<HpkeKeyPair>, Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let ek = Self::enc_key(epoch)?;
        let raw: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT key_pairs FROM mls_epoch_key_pairs
                 WHERE group_id = ?1 AND epoch_key = ?2 AND leaf_index = ?3",
                params![gid, ek, leaf_index],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(bytes) => Self::dec_val(&bytes),
            None => Ok(Vec::new()),
        }
    }

    fn key_package<
        KeyPackageRef: traits::HashReference<CURRENT_VERSION>,
        KeyPackage: traits::KeyPackage<CURRENT_VERSION>,
    >(
        &self,
        hash_ref: &KeyPackageRef,
    ) -> Result<Option<KeyPackage>, Self::Error> {
        self.get_kv(NS_KEY_PACKAGE, hash_ref)
    }

    fn psk<PskBundle: traits::PskBundle<CURRENT_VERSION>, PskId: traits::PskId<CURRENT_VERSION>>(
        &self,
        psk_id: &PskId,
    ) -> Result<Option<PskBundle>, Self::Error> {
        self.get_kv(NS_PSK, psk_id)
    }

    // --- 组状态删除 ---

    fn remove_proposal<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ProposalRef: traits::ProposalRef<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        proposal_ref: &ProposalRef,
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let pref = Self::enc_key(proposal_ref)?;
        self.conn.execute(
            "DELETE FROM mls_proposals WHERE group_id = ?1 AND proposal_ref = ?2",
            params![gid, pref],
        )?;
        Ok(())
    }

    fn delete_own_leaf_nodes<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        self.conn.execute(
            "DELETE FROM mls_own_leaf_nodes WHERE group_id = ?1",
            params![gid],
        )?;
        Ok(())
    }

    fn delete_group_config<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_JOIN_CONFIG, group_id)
    }

    fn delete_tree<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_TREE, group_id)
    }

    fn delete_confirmation_tag<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_CONFIRMATION_TAG, group_id)
    }

    fn delete_group_state<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_GROUP_STATE, group_id)
    }

    fn delete_context<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_GROUP_CONTEXT, group_id)
    }

    fn delete_interim_transcript_hash<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_INTERIM_TRANSCRIPT_HASH, group_id)
    }

    fn delete_message_secrets<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_MESSAGE_SECRETS, group_id)
    }

    fn delete_all_resumption_psk_secrets<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_RESUMPTION_PSK, group_id)
    }

    fn delete_own_leaf_index<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_OWN_LEAF_INDEX, group_id)
    }

    fn delete_group_epoch_secrets<GroupId: traits::GroupId<CURRENT_VERSION>>(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_EPOCH_SECRETS, group_id)
    }

    fn clear_proposal_queue<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        ProposalRef: traits::ProposalRef<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        self.conn.execute(
            "DELETE FROM mls_proposals WHERE group_id = ?1",
            params![gid],
        )?;
        Ok(())
    }

    // --- 密钥对象删除 ---

    fn delete_signature_key_pair<
        SignaturePublicKey: traits::SignaturePublicKey<CURRENT_VERSION>,
    >(
        &self,
        public_key: &SignaturePublicKey,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_SIGNATURE_KEY_PAIR, public_key)
    }

    fn delete_encryption_key_pair<EncryptionKey: traits::EncryptionKey<CURRENT_VERSION>>(
        &self,
        public_key: &EncryptionKey,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_ENCRYPTION_KEY_PAIR, public_key)
    }

    fn delete_encryption_epoch_key_pairs<
        GroupId: traits::GroupId<CURRENT_VERSION>,
        EpochKey: traits::EpochKey<CURRENT_VERSION>,
    >(
        &self,
        group_id: &GroupId,
        epoch: &EpochKey,
        leaf_index: u32,
    ) -> Result<(), Self::Error> {
        let gid = Self::enc_key(group_id)?;
        let ek = Self::enc_key(epoch)?;
        self.conn.execute(
            "DELETE FROM mls_epoch_key_pairs
             WHERE group_id = ?1 AND epoch_key = ?2 AND leaf_index = ?3",
            params![gid, ek, leaf_index],
        )?;
        Ok(())
    }

    fn delete_key_package<KeyPackageRef: traits::HashReference<CURRENT_VERSION>>(
        &self,
        hash_ref: &KeyPackageRef,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_KEY_PACKAGE, hash_ref)
    }

    fn delete_psk<PskKey: traits::PskId<CURRENT_VERSION>>(
        &self,
        psk_id: &PskKey,
    ) -> Result<(), Self::Error> {
        self.del_kv(NS_PSK, psk_id)
    }
}
