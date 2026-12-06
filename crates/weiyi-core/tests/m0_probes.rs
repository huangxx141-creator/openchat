//! M0 两个核心技术探针：
//! - 探针 A：SQLCipher 真实加密、错误密钥拒绝、磁盘原始字节零明文扫描、重启持久化恢复。
//! - 探针 B：OpenMLS（RFC 9420）三成员建群、同 SQLCipher 原子持久化重启、新成员拒读加入前旧文、
//!   移除成员推进 Epoch 后拒读新文而本地历史仍可读、乱序与旧 Epoch 密文拒收验证。

use std::fs;

use rusqlite::TransactionBehavior;
use tempfile::tempdir;
use weiyi_core::mls::{
    MlsCredentialBundle, MlsInboundOutcome, add_members_and_merge, create_mls_group,
    encrypt_application_message, find_member_leaf_index, join_mls_group_from_welcome,
    load_mls_group, parse_and_validate_key_package, process_mls_message, remove_members_and_merge,
};
use weiyi_core::{
    CoreError, KeystoreSecurityLevel, SqlCipherDb, SqlCipherKey, StaticMasterKeyProvider,
};

fn contains_subsequence(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// 探针 A：SQLCipher 加密、错误密钥失败、磁盘零明文、重启完整可读。
#[test]
fn m0_probe_a_sqlcipher_encryption_and_restart_persistence() {
    let dir = tempdir().expect("创建临时目录失败");
    let db_path = dir.path().join("weiyi_probe_a.db");
    let canary = "WEIYI_M0_PROBE_A_CANARY_884219_SECRET_PLAINTEXT";

    // 1. 生成独立随机 32 字节密钥并通过 MasterKeyProvider 打开加密库。
    let good_key = SqlCipherKey::generate();
    let provider =
        StaticMasterKeyProvider::new(good_key.clone(), KeystoreSecurityLevel::TestMemory);
    let db = SqlCipherDb::open(&db_path, &provider).expect("首次打开 SQLCipher 数据库失败");
    assert!(
        !db.cipher_version().is_empty(),
        "必须链接真实 SQLCipher 扩展"
    );

    // 写入含唯一明文探针标记的业务记录。
    db.conn()
        .execute_batch(
            "CREATE TABLE probe_messages (
                id TEXT PRIMARY KEY,
                body TEXT NOT NULL
            );",
        )
        .expect("创建测试表失败");
    db.conn()
        .execute(
            "INSERT INTO probe_messages (id, body) VALUES (?1, ?2)",
            rusqlite::params!["msg-1", canary],
        )
        .expect("写入探针记录失败");

    // 2. 在 WAL 尚未关闭时先扫描磁盘所有文件（.db / -wal / -shm），确认零明文。
    for suffix in ["", "-wal", "-shm"] {
        let p = dir.path().join(format!("weiyi_probe_a.db{suffix}"));
        if p.exists() {
            let bytes = fs::read(&p).expect("读取磁盘文件失败");
            assert!(
                !contains_subsequence(&bytes, canary.as_bytes()),
                "打开态磁盘文件 {:?} 绝不能出现明文标记！",
                p
            );
        }
    }

    // 关闭连接（同时执行 WAL TRUNCATE checkpoint）。
    db.close().expect("关闭 SQLCipher 数据库失败");

    // 3. 扫描关闭后的原始 .db 文件字节：确认头部不是明文 SQLite 且不含测试标记明文。
    let raw_db_bytes = fs::read(&db_path).expect("读取加密 .db 原始字节失败");
    assert!(raw_db_bytes.len() >= 4096, "加密数据库应至少包含一页数据");
    assert!(
        !raw_db_bytes.starts_with(b"SQLite format 3\0"),
        "文件头绝不能是明文 SQLite format 3"
    );
    assert!(
        !contains_subsequence(&raw_db_bytes, canary.as_bytes()),
        "关闭后 .db 磁盘原始字节绝不能包含明文标记"
    );

    // 4. 用错误密钥尝试打开必须失败。
    let wrong_key = SqlCipherKey::generate();
    let wrong_provider = StaticMasterKeyProvider::new(wrong_key, KeystoreSecurityLevel::TestMemory);
    let open_wrong = SqlCipherDb::open(&db_path, &wrong_provider);
    match open_wrong {
        Err(CoreError::WrongDatabaseKey(_)) => {}
        Err(other) => panic!("错误密钥应返回 WrongDatabaseKey，实际为: {other:?}"),
        Ok(_) => panic!("使用错误密钥绝不能打开 SQLCipher 数据库"),
    }

    // 5. 使用正确密钥“重启”重新打开，确认数据完整可读。
    let reopened = SqlCipherDb::open(&db_path, &provider).expect("正确密钥重启打开失败");
    let loaded_body: String = reopened
        .conn()
        .query_row(
            "SELECT body FROM probe_messages WHERE id = 'msg-1'",
            [],
            |row| row.get(0),
        )
        .expect("重启后读取探针记录失败");
    assert_eq!(loaded_body, canary);
    reopened.close().expect("关闭重启后的数据库失败");
}

struct ProbeClient {
    name: &'static str,
    db_path: std::path::PathBuf,
    key: SqlCipherKey,
    db: SqlCipherDb,
    identity_bytes: Vec<u8>,
    sig_pub_key: Vec<u8>,
    bundle: MlsCredentialBundle,
}

impl ProbeClient {
    fn new(dir: &std::path::Path, name: &'static str) -> Self {
        let db_path = dir.join(format!("{name}.db"));
        let key = SqlCipherKey::generate();
        let provider = StaticMasterKeyProvider::new(key.clone(), KeystoreSecurityLevel::TestMemory);
        let db = SqlCipherDb::open(&db_path, &provider).expect("打开客户端 SQLCipher 失败");
        db.conn()
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS local_history (
                    msg_id TEXT PRIMARY KEY,
                    epoch  INTEGER NOT NULL,
                    sender TEXT NOT NULL,
                    body   TEXT NOT NULL
                );",
            )
            .expect("创建本地历史表失败");
        let identity_bytes = format!("device:{name}").into_bytes();
        let bundle = MlsCredentialBundle::generate_and_store(db.conn(), identity_bytes.clone())
            .expect("生成 MLS 凭据失败");
        let sig_pub_key = bundle.signer.to_public_vec();
        Self {
            name,
            db_path,
            key,
            db,
            identity_bytes,
            sig_pub_key,
            bundle,
        }
    }

    /// 模拟完整进程重启：关闭 SQLCipher 后重新打开，并仅从 SQLCipher 恢复签名密钥与 MLS 组状态。
    fn restart(self) -> Self {
        let Self {
            name,
            db_path,
            key,
            db,
            identity_bytes,
            sig_pub_key,
            bundle: _,
        } = self;
        db.close().expect("重启前关闭 SQLCipher 失败");
        let provider = StaticMasterKeyProvider::new(key.clone(), KeystoreSecurityLevel::TestMemory);
        let db = SqlCipherDb::open(&db_path, &provider).expect("重启后打开 SQLCipher 失败");
        let bundle = MlsCredentialBundle::load(db.conn(), identity_bytes.clone(), &sig_pub_key)
            .expect("重启后从 SQLCipher 恢复 MLS 签名密钥失败");
        Self {
            name,
            db_path,
            key,
            db,
            identity_bytes,
            sig_pub_key,
            bundle,
        }
    }

    fn key_package_bytes(&self) -> Vec<u8> {
        self.bundle
            .generate_key_package_bytes(self.db.conn())
            .expect("生成 KeyPackage 失败")
    }

    fn load_group(&self, group_id: &[u8]) -> openmls::prelude::MlsGroup {
        load_mls_group(self.db.conn(), group_id).expect("从 SQLCipher 加载 OpenMLS 组失败")
    }

    fn decrypt_and_persist_atomic(
        &mut self,
        group_id: &[u8],
        msg_id: &str,
        ciphertext: &[u8],
    ) -> Result<(String, u64, String), CoreError> {
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut group = load_mls_group(&tx, group_id)?;
        let outcome = process_mls_message(&tx, &mut group, ciphertext)?;
        match outcome {
            MlsInboundOutcome::ApplicationMessage {
                sender_identity,
                epoch,
                plaintext,
            } => {
                let sender = String::from_utf8_lossy(&sender_identity).to_string();
                let body =
                    String::from_utf8(plaintext).map_err(|e| CoreError::Codec(e.to_string()))?;
                tx.execute(
                    "INSERT INTO local_history (msg_id, epoch, sender, body) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![msg_id, epoch as i64, &sender, &body],
                )?;
                tx.commit()?;
                Ok((sender, epoch, body))
            }
            other => Err(CoreError::InvalidState(format!(
                "期望应用消息，实际收到: {other:?}"
            ))),
        }
    }

    fn apply_commit_atomic(
        &mut self,
        group_id: &[u8],
        commit_bytes: &[u8],
    ) -> Result<(u64, bool), CoreError> {
        let tx = self
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut group = load_mls_group(&tx, group_id)?;
        let outcome = process_mls_message(&tx, &mut group, commit_bytes)?;
        match outcome {
            MlsInboundOutcome::CommitMerged {
                new_epoch,
                self_removed,
            } => {
                tx.commit()?;
                Ok((new_epoch, self_removed))
            }
            other => Err(CoreError::InvalidState(format!(
                "期望 Commit，实际收到: {other:?}"
            ))),
        }
    }

    fn read_local_history(&self) -> Vec<(String, String)> {
        let mut stmt = self
            .db
            .conn()
            .prepare("SELECT msg_id, body FROM local_history ORDER BY rowid ASC")
            .expect("准备查询历史失败");
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("查询历史失败")
            .map(|r| r.expect("读取行失败"))
            .collect()
    }
}

/// 探针 B：OpenMLS 三成员建群、重启持久、新成员拒读旧文、移除成员拒读新文与乱序/旧 Epoch 校验。
#[test]
fn m0_probe_b_openmls_three_members_forward_secrecy_removal_and_restart() {
    let dir = tempdir().expect("创建临时目录失败");
    let group_id = b"weiyi-m0-probe-group-001";

    let mut alice = ProbeClient::new(dir.path(), "alice");
    let mut bob = ProbeClient::new(dir.path(), "bob");
    let mut carol = ProbeClient::new(dir.path(), "carol");
    let mut dave = ProbeClient::new(dir.path(), "dave");

    // 1. 群主 Alice 建群，并在同一事务中邀请 Bob 与 Carol。
    let kp_bob = parse_and_validate_key_package(alice.db.conn(), &bob.key_package_bytes())
        .expect("校验 Bob KeyPackage 失败");
    let kp_carol = parse_and_validate_key_package(alice.db.conn(), &carol.key_package_bytes())
        .expect("校验 Carol KeyPackage 失败");

    let (_commit_bc, welcome_bc, epoch_after_bc) = {
        let tx = alice
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let mut group = create_mls_group(&tx, &alice.bundle, group_id).expect("Alice 建群失败");
        let res = add_members_and_merge(&tx, &mut group, &alice.bundle, &[kp_bob, kp_carol])
            .expect("Alice 添加 B/C 失败");
        tx.commit().unwrap();
        res
    };
    assert_eq!(epoch_after_bc, 1);

    // Bob 和 Carol 通过 Welcome 入群（各自独立 SQLCipher 库）。
    {
        let tx = bob
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let g = join_mls_group_from_welcome(&tx, &welcome_bc).expect("Bob 入群失败");
        assert_eq!(g.epoch().as_u64(), 1);
        tx.commit().unwrap();
    }
    {
        let tx = carol
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let g = join_mls_group_from_welcome(&tx, &welcome_bc).expect("Carol 入群失败");
        assert_eq!(g.epoch().as_u64(), 1);
        tx.commit().unwrap();
    }

    // 2. 三人互通消息（同时保留一条 Epoch 1 密文，稍后测试新成员 Dave 无法解密旧文）。
    let (ct_a1, ep_a1) = {
        let mut g = alice.load_group(group_id);
        encrypt_application_message(
            alice.db.conn(),
            &mut g,
            &alice.bundle,
            b"hello-from-alice-ep1",
        )
        .expect("Alice 加密失败")
    };
    assert_eq!(ep_a1, 1);

    // 验证 Bob、Carol 均可解密，且写入各自本地历史。
    let (s_b, e_b, body_b) = bob
        .decrypt_and_persist_atomic(group_id, "m-a1", &ct_a1)
        .expect("Bob 解密 A1 失败");
    assert_eq!(
        (s_b.as_str(), e_b, body_b.as_str()),
        ("device:alice", 1, "hello-from-alice-ep1")
    );

    let (s_c, e_c, body_c) = carol
        .decrypt_and_persist_atomic(group_id, "m-a1", &ct_a1)
        .expect("Carol 解密 A1 失败");
    assert_eq!(
        (s_c.as_str(), e_c, body_c.as_str()),
        ("device:alice", 1, "hello-from-alice-ep1")
    );

    // 验证原子事务回滚特性：模拟解密后回滚事务，确保 MLS ratchet 未被破坏，重试仍可成功解密。
    let (ct_b1, _) = {
        let mut g = bob.load_group(group_id);
        encrypt_application_message(bob.db.conn(), &mut g, &bob.bundle, b"hello-from-bob-ep1")
            .expect("Bob 加密失败")
    };
    {
        let tx = carol
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let mut g = load_mls_group(&tx, group_id).unwrap();
        let out = process_mls_message(&tx, &mut g, &ct_b1).unwrap();
        assert!(matches!(out, MlsInboundOutcome::ApplicationMessage { .. }));
        // 故意不 commit（模拟 BeforeCommit 崩溃回滚）
        drop(tx);
    }
    // 回滚后 Carol 重试解密同一条 ct_b1 必须成功！
    let (_, _, body_c_retry) = carol
        .decrypt_and_persist_atomic(group_id, "m-b1", &ct_b1)
        .expect("事务回滚后重试解密应完整成功");
    assert_eq!(body_c_retry, "hello-from-bob-ep1");
    let (_, _, body_a_b1) = alice
        .decrypt_and_persist_atomic(group_id, "m-b1", &ct_b1)
        .expect("Alice 解密 B1 失败");
    assert_eq!(body_a_b1, "hello-from-bob-ep1");

    // 3. Bob 与 Carol 完整重启（关闭并重开 SQLCipher，仅从数据库加载全部 OpenMLS 状态）。
    let mut bob = bob.restart();
    let mut carol = carol.restart();

    // 验证重启后 Carol 发消息、Alice 和 Bob 都能正常解密（同时测试同一 Epoch 内轻微乱序到达）。
    let (ct_c1, _) = {
        let mut g = carol.load_group(group_id);
        encrypt_application_message(
            carol.db.conn(),
            &mut g,
            &carol.bundle,
            b"carol-after-restart-1",
        )
        .expect("Carol 重启后加密 1 失败")
    };
    let (ct_c2, _) = {
        let mut g = carol.load_group(group_id);
        encrypt_application_message(
            carol.db.conn(),
            &mut g,
            &carol.bundle,
            b"carol-after-restart-2",
        )
        .expect("Carol 重启后加密 2 失败")
    };
    // Bob 故意乱序先收 ct_c2 再收 ct_c1（同 Epoch 内 OpenMLS 应支持有限乱序）。
    let (_, _, b_c2) = bob
        .decrypt_and_persist_atomic(group_id, "m-c2", &ct_c2)
        .expect("Bob 重启后乱序解密 C2 失败");
    let (_, _, b_c1) = bob
        .decrypt_and_persist_atomic(group_id, "m-c1", &ct_c1)
        .expect("Bob 重启后乱序解密 C1 失败");
    assert_eq!(b_c2, "carol-after-restart-2");
    assert_eq!(b_c1, "carol-after-restart-1");

    // Alice 正常顺序收 ct_c1, ct_c2。
    alice
        .decrypt_and_persist_atomic(group_id, "m-c1", &ct_c1)
        .expect("Alice 解密 C1 失败");
    alice
        .decrypt_and_persist_atomic(group_id, "m-c2", &ct_c2)
        .expect("Alice 解密 C2 失败");

    // 4. 新成员 Dave 后来加入（Epoch 1 -> 2）。
    let kp_dave = parse_and_validate_key_package(alice.db.conn(), &dave.key_package_bytes())
        .expect("校验 Dave KeyPackage 失败");
    let (commit_add_d, welcome_d, epoch_after_d) = {
        let tx = alice
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let mut g = load_mls_group(&tx, group_id).unwrap();
        let res = add_members_and_merge(&tx, &mut g, &alice.bundle, &[kp_dave])
            .expect("Alice 添加 Dave 失败");
        tx.commit().unwrap();
        res
    };
    assert_eq!(epoch_after_d, 2);

    assert_eq!(
        bob.apply_commit_atomic(group_id, &commit_add_d)
            .expect("Bob 应用添加 D 的 Commit 失败"),
        (2, false)
    );
    assert_eq!(
        carol
            .apply_commit_atomic(group_id, &commit_add_d)
            .expect("Carol 应用添加 D 的 Commit 失败"),
        (2, false)
    );
    {
        let tx = dave
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let g = join_mls_group_from_welcome(&tx, &welcome_d).expect("Dave 入群失败");
        assert_eq!(g.epoch().as_u64(), 2);
        tx.commit().unwrap();
    }

    // 关键安全断言 1：新成员 Dave 拿加入前（Epoch 1）的密文尝试解密必须失败！
    assert!(
        dave.decrypt_and_persist_atomic(group_id, "old-a1", &ct_a1)
            .is_err(),
        "新成员 Dave 绝不能解密加入前的历史 Epoch 密文"
    );

    // 同时验证已有成员（Carol 在 Epoch 2）收到旧 Epoch 1 密文（且 max_past_epochs = 0）也应拒收。
    let (ct_old_ep1_copy, _) = (ct_a1.clone(), 1u64);
    assert!(
        carol
            .decrypt_and_persist_atomic(group_id, "replay-old-ep1", &ct_old_ep1_copy)
            .is_err(),
        "推进至新 Epoch 后，旧 Epoch 密文必须拒收"
    );

    // 5. 群主 Alice 移除 Bob 并推进至 Epoch 3。
    let (commit_remove_b, epoch_after_rm_b) = {
        let tx = alice
            .db
            .conn_mut()
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let mut g = load_mls_group(&tx, group_id).unwrap();
        let bob_leaf =
            find_member_leaf_index(&g, &bob.identity_bytes).expect("组树中必须能定位 Bob 叶子索引");
        let res = remove_members_and_merge(&tx, &mut g, &alice.bundle, &[bob_leaf])
            .expect("Alice 移除 Bob 失败");
        tx.commit().unwrap();
        res
    };
    assert_eq!(epoch_after_rm_b, 3);

    // Carol 与 Dave 应用移除 Bob 的 Commit，进入 Epoch 3。
    assert_eq!(
        carol
            .apply_commit_atomic(group_id, &commit_remove_b)
            .expect("Carol 应用移除 B 的 Commit 失败"),
        (3, false)
    );
    assert_eq!(
        dave.apply_commit_atomic(group_id, &commit_remove_b)
            .expect("Dave 应用移除 B 的 Commit 失败"),
        (3, false)
    );

    // 在 Epoch 3 下，Alice 与 Carol 互通新消息（包含唯一检测串）。
    let secret_ep3 = "SECRET_AFTER_BOB_REMOVED_EPOCH3_77412";
    let (ct_a_ep3, ep_a3) = {
        let mut g = alice.load_group(group_id);
        encrypt_application_message(
            alice.db.conn(),
            &mut g,
            &alice.bundle,
            secret_ep3.as_bytes(),
        )
        .expect("Alice Epoch 3 加密失败")
    };
    assert_eq!(ep_a3, 3);

    // Carol 和 Dave 正常解密新消息。
    let (_, _, c_ep3) = carol
        .decrypt_and_persist_atomic(group_id, "m-a-ep3", &ct_a_ep3)
        .expect("Carol 应可解密 Epoch 3 新消息");
    assert_eq!(c_ep3, secret_ep3);
    let (_, _, d_ep3) = dave
        .decrypt_and_persist_atomic(group_id, "m-a-ep3", &ct_a_ep3)
        .expect("Dave 应可解密 Epoch 3 新消息");
    assert_eq!(d_ep3, secret_ep3);

    // 关键安全断言 2（未应用移除 Commit 的 Bob）：Bob 停留在 Epoch 2，拿到 Epoch 3 密文必须解密失败！
    assert!(
        bob.decrypt_and_persist_atomic(group_id, "steal-ep3-before-commit", &ct_a_ep3)
            .is_err(),
        "未处理移除 Commit 的 Bob 绝不能解密 Epoch 3 新密文"
    );

    // 关键安全断言 3（已应用移除 Commit 的 Bob）：Bob 合并移除自己的 Commit 后，
    // `self_removed == true`，组处于非活动状态，既不能解密新消息，也不能再发新消息！
    let (_, bob_self_removed) = bob
        .apply_commit_atomic(group_id, &commit_remove_b)
        .expect("Bob 处理移除自身的 Commit 应成功识别被移除");
    assert!(bob_self_removed, "Bob 必须被标记为 self_removed");

    assert!(
        bob.decrypt_and_persist_atomic(group_id, "steal-ep3-after-commit", &ct_a_ep3)
            .is_err(),
        "被移除后的 Bob 绝不能解密新 Epoch 密文"
    );
    {
        let mut g_bob = bob.load_group(group_id);
        assert!(
            encrypt_application_message(bob.db.conn(), &mut g_bob, &bob.bundle, b"bob-cannot-send")
                .is_err(),
            "被移除后的 Bob 绝不能再加密发送消息"
        );
    }

    // 关键断言 4：被移除的 Bob 本地历史记录依然完整可读！
    let bob_history = bob.read_local_history();
    assert_eq!(
        bob_history.len(),
        3,
        "Bob 本地历史应完整保留被移除前的 3 条消息"
    );
    assert_eq!(bob_history[0].1, "hello-from-alice-ep1");
    assert_eq!(bob_history[1].1, "carol-after-restart-2");
    assert_eq!(bob_history[2].1, "carol-after-restart-1");

    // 6. 顺带扫描 Bob 的磁盘 SQLCipher 文件，确认历史正文同样零明文泄漏。
    let bob_db_path = bob.db_path.clone();
    bob.db.close().unwrap();
    let bob_raw = fs::read(&bob_db_path).unwrap();
    assert!(
        !contains_subsequence(&bob_raw, b"hello-from-alice-ep1"),
        "Bob SQLCipher 磁盘文件绝不能包含明文历史消息"
    );
    assert_eq!(alice.name, "alice");
}
