//! 基于真实 OpenMLS（RFC 9420）的端到端加密组会话封装。
//!
//! 单聊（2 成员设备组）与群聊（最多 20 成员设备组）共享同一套 OpenMLS 内核，
//! 统一使用 `MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519` 密码套件，
//! 并将全部 MLS 状态通过 `SqlCipherMlsStorage` 持久化在同一 SQLCipher 事务连接中。

use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::RustCrypto;
use openmls_traits::OpenMlsProvider;
use rusqlite::Connection;
use tls_codec::{Deserialize as TlsDeserialize, Serialize as TlsSerialize};

use crate::error::{CoreError, CoreResult};
use crate::storage::mls_storage::SqlCipherMlsStorage;

/// OpenChat 唯一标准 MLS 密码套件（RFC 9420 标准套件 0x0001）。
pub const WEIYI_CIPHERSUITE: Ciphersuite =
    Ciphersuite::MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519;

/// OpenChat 唯一标准 MLS 签名算法（Ed25519）。
pub const WEIYI_SIGNATURE_SCHEME: SignatureScheme = SignatureScheme::ED25519;

/// OpenMLS 统一运行提供者：RustCrypto 密码原语 + SQLCipher 原子事务存储。
pub struct WeiYiMlsProvider<'a> {
    crypto: RustCrypto,
    storage: SqlCipherMlsStorage<'a>,
}

impl<'a> WeiYiMlsProvider<'a> {
    /// 绑定当前 SQLCipher 连接（可直接传入活动事务 `&Transaction` 实现原子提交）。
    pub fn new(conn: &'a Connection) -> Self {
        Self {
            crypto: RustCrypto::default(),
            storage: SqlCipherMlsStorage::new(conn),
        }
    }
}

impl<'a> OpenMlsProvider for WeiYiMlsProvider<'a> {
    type CryptoProvider = RustCrypto;
    type RandProvider = RustCrypto;
    type StorageProvider = SqlCipherMlsStorage<'a>;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &Self::RandProvider {
        &self.crypto
    }
}

/// 本地设备的 OpenMLS 凭据与签名密钥束（身份标识为 UTF-8 编码的 `device_id` 或 `account_id:device_id`）。
pub struct MlsCredentialBundle {
    pub identity: Vec<u8>,
    pub credential_with_key: CredentialWithKey,
    pub signer: SignatureKeyPair,
}

impl MlsCredentialBundle {
    /// 生成全新的 Ed25519 签名密钥对并写入 SQLCipher 存储。
    pub fn generate_and_store(conn: &Connection, identity: impl Into<Vec<u8>>) -> CoreResult<Self> {
        let identity = identity.into();
        let provider = WeiYiMlsProvider::new(conn);
        let signer = SignatureKeyPair::new(WEIYI_SIGNATURE_SCHEME)
            .map_err(|e| CoreError::Mls(format!("生成 MLS 签名密钥失败: {e:?}")))?;
        signer
            .store(provider.storage())
            .map_err(|e| CoreError::Mls(format!("持久化 MLS 签名密钥失败: {e}")))?;
        let credential = BasicCredential::new(identity.clone());
        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };
        Ok(Self {
            identity,
            credential_with_key,
            signer,
        })
    }

    /// 从已知 Ed25519 公私钥字节构建并持久化（用于与账号/设备身份密钥保持一致）。
    pub fn from_raw_ed25519_and_store(
        conn: &Connection,
        identity: impl Into<Vec<u8>>,
        private_key_32: [u8; 32],
        public_key_32: [u8; 32],
    ) -> CoreResult<Self> {
        let identity = identity.into();
        let provider = WeiYiMlsProvider::new(conn);
        let signer = SignatureKeyPair::from_raw(
            WEIYI_SIGNATURE_SCHEME,
            private_key_32.to_vec(),
            public_key_32.to_vec(),
        );
        signer
            .store(provider.storage())
            .map_err(|e| CoreError::Mls(format!("持久化 MLS 签名密钥失败: {e}")))?;
        let credential = BasicCredential::new(identity.clone());
        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };
        Ok(Self {
            identity,
            credential_with_key,
            signer,
        })
    }

    /// 从 SQLCipher 存储恢复已有签名密钥对（用于客户端重启恢复）。
    pub fn load(
        conn: &Connection,
        identity: impl Into<Vec<u8>>,
        public_key: &[u8],
    ) -> CoreResult<Self> {
        let identity = identity.into();
        let provider = WeiYiMlsProvider::new(conn);
        let signer = SignatureKeyPair::read(provider.storage(), public_key, WEIYI_SIGNATURE_SCHEME)
            .ok_or_else(|| CoreError::NotFound("SQLCipher 中未找到对应的 MLS 签名密钥对".into()))?;
        let credential = BasicCredential::new(identity.clone());
        let credential_with_key = CredentialWithKey {
            credential: credential.into(),
            signature_key: signer.public().into(),
        };
        Ok(Self {
            identity,
            credential_with_key,
            signer,
        })
    }

    /// 生成一个新的单次使用 OpenMLS `KeyPackage` 并返回其 TLS 序列化字节（用于建聊/入群）。
    pub fn generate_key_package_bytes(&self, conn: &Connection) -> CoreResult<Vec<u8>> {
        let provider = WeiYiMlsProvider::new(conn);
        let kp_bundle = KeyPackage::builder()
            .build(
                WEIYI_CIPHERSUITE,
                &provider,
                &self.signer,
                self.credential_with_key.clone(),
            )
            .map_err(|e| CoreError::Mls(format!("生成 KeyPackage 失败: {e:?}")))?;
        let kp_out = MlsMessageOut::from(kp_bundle.key_package().clone());
        kp_out
            .tls_serialize_detached()
            .map_err(|e| CoreError::Codec(format!("序列化 KeyPackage 失败: {e}")))
    }
}

/// 构造 OpenChat 标准 `MlsGroupCreateConfig`：
/// - 启用 ratchet tree 扩展（使 Welcome 自带棘轮树，无中心服务器也能可靠入群）；
/// - `max_past_epochs = 0` 以保证移除与 Epoch 切换后即刻前向/后向隔离；
/// - `SenderRatchetConfiguration(64, 10_000)` 允许同 Epoch 内有限乱序及高频定向 E2E 回执跳过。
pub fn default_create_config() -> MlsGroupCreateConfig {
    MlsGroupCreateConfig::builder()
        .ciphersuite(WEIYI_CIPHERSUITE)
        .use_ratchet_tree_extension(true)
        .max_past_epochs(0)
        .sender_ratchet_configuration(SenderRatchetConfiguration::new(64, 10_000))
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .build()
}

/// 构造 OpenChat 标准 `MlsGroupJoinConfig`。
pub fn default_join_config() -> MlsGroupJoinConfig {
    MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .max_past_epochs(0)
        .sender_ratchet_configuration(SenderRatchetConfiguration::new(64, 10_000))
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .build()
}

/// 解析并校验对端发来的 `KeyPackage` TLS 字节。
pub fn parse_and_validate_key_package(conn: &Connection, bytes: &[u8]) -> CoreResult<KeyPackage> {
    let provider = WeiYiMlsProvider::new(conn);
    let msg_in = MlsMessageIn::tls_deserialize_exact(bytes)
        .map_err(|e| CoreError::Mls(format!("反序列化 KeyPackage 失败: {e}")))?;
    let kp_in = match msg_in.extract() {
        MlsMessageBodyIn::KeyPackage(kp) => kp,
        _ => return Err(CoreError::Mls("报文类型不是 KeyPackage".into())),
    };
    let verified = kp_in
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(|e| CoreError::Mls(format!("校验 KeyPackage 签名/生命周期失败: {e:?}")))?;
    Ok(verified)
}

/// 在给定连接（或事务）上创建全新 OpenMLS 组（指定稳定 `group_id` 字节）。
pub fn create_mls_group(
    conn: &Connection,
    bundle: &MlsCredentialBundle,
    group_id_bytes: &[u8],
) -> CoreResult<MlsGroup> {
    let provider = WeiYiMlsProvider::new(conn);
    let cfg = default_create_config();
    let gid = GroupId::from_slice(group_id_bytes);
    MlsGroup::new_with_group_id(
        &provider,
        &bundle.signer,
        &cfg,
        gid,
        bundle.credential_with_key.clone(),
    )
    .map_err(|e| CoreError::Mls(format!("创建 OpenMLS 组失败: {e:?}")))
}

/// 从 SQLCipher 加载已有 OpenMLS 组状态。
pub fn load_mls_group(conn: &Connection, group_id_bytes: &[u8]) -> CoreResult<MlsGroup> {
    let provider = WeiYiMlsProvider::new(conn);
    let gid = GroupId::from_slice(group_id_bytes);
    MlsGroup::load(provider.storage(), &gid)
        .map_err(|e| CoreError::Mls(format!("读取 OpenMLS 组失败: {e:?}")))?
        .ok_or_else(|| CoreError::NotFound("SQLCipher 中未找到指定的 OpenMLS 组".into()))
}

/// 序列化 `MlsMessageOut` 为 TLS 字节流。
pub fn serialize_mls_out(msg: &MlsMessageOut) -> CoreResult<Vec<u8>> {
    msg.tls_serialize_detached()
        .map_err(|e| CoreError::Codec(format!("序列化 MLS 消息失败: {e}")))
}

/// 从 `Welcome` TLS 字节加入 OpenMLS 组并持久化到 SQLCipher。
pub fn join_mls_group_from_welcome(
    conn: &Connection,
    welcome_bytes: &[u8],
) -> CoreResult<MlsGroup> {
    let provider = WeiYiMlsProvider::new(conn);
    let msg_in = MlsMessageIn::tls_deserialize_exact(welcome_bytes)
        .map_err(|e| CoreError::Mls(format!("反序列化 Welcome 失败: {e}")))?;
    let welcome = match msg_in.extract() {
        MlsMessageBodyIn::Welcome(w) => w,
        _ => return Err(CoreError::Mls("报文类型不是 Welcome".into())),
    };
    let join_cfg = default_join_config();
    let staged = StagedWelcome::new_from_welcome(&provider, &join_cfg, welcome, None)
        .map_err(|e| CoreError::Mls(format!("处理 Welcome 失败: {e:?}")))?;
    staged
        .into_group(&provider)
        .map_err(|e| CoreError::Mls(format!("固化 Welcome 入群状态失败: {e:?}")))
}

/// 群主添加成员并返回 `(commit_bytes, welcome_bytes, new_epoch)`；
/// 同时自动将本地 pending commit 合并进组状态。
pub fn add_members_and_merge(
    conn: &Connection,
    group: &mut MlsGroup,
    bundle: &MlsCredentialBundle,
    key_packages: &[KeyPackage],
) -> CoreResult<(Vec<u8>, Vec<u8>, u64)> {
    let provider = WeiYiMlsProvider::new(conn);
    let (commit_out, welcome_out, _group_info) = group
        .add_members(&provider, &bundle.signer, key_packages)
        .map_err(|e| CoreError::Mls(format!("OpenMLS 添加成员失败: {e:?}")))?;
    group
        .merge_pending_commit(&provider)
        .map_err(|e| CoreError::Mls(format!("OpenMLS 合并待提交变更失败: {e:?}")))?;
    let commit_bytes = serialize_mls_out(&commit_out)?;
    let welcome_bytes = serialize_mls_out(&welcome_out)?;
    Ok((commit_bytes, welcome_bytes, group.epoch().as_u64()))
}

/// 按成员身份字节在当前组树中查找其 `LeafNodeIndex`。
pub fn find_member_leaf_index(group: &MlsGroup, identity: &[u8]) -> Option<LeafNodeIndex> {
    group.members().find_map(|m| {
        if let CredentialType::Basic = m.credential.credential_type() {
            let basic = BasicCredential::try_from(m.credential).ok()?;
            if basic.identity() == identity {
                return Some(m.index);
            }
        }
        None
    })
}

/// 群主移除指定成员叶子并推进 Epoch，返回 `(commit_bytes, new_epoch)`。
pub fn remove_members_and_merge(
    conn: &Connection,
    group: &mut MlsGroup,
    bundle: &MlsCredentialBundle,
    leaf_indices: &[LeafNodeIndex],
) -> CoreResult<(Vec<u8>, u64)> {
    let provider = WeiYiMlsProvider::new(conn);
    let (commit_out, _welcome_opt, _group_info) = group
        .remove_members(&provider, &bundle.signer, leaf_indices)
        .map_err(|e| CoreError::Mls(format!("OpenMLS 移除成员失败: {e:?}")))?;
    group
        .merge_pending_commit(&provider)
        .map_err(|e| CoreError::Mls(format!("OpenMLS 合并移除提交失败: {e:?}")))?;
    let commit_bytes = serialize_mls_out(&commit_out)?;
    Ok((commit_bytes, group.epoch().as_u64()))
}

/// 对业务应用载荷执行一次 MLS 组加密，返回 TLS 密文字节与当前 Epoch。
pub fn encrypt_application_message(
    conn: &Connection,
    group: &mut MlsGroup,
    bundle: &MlsCredentialBundle,
    plaintext: &[u8],
) -> CoreResult<(Vec<u8>, u64)> {
    let provider = WeiYiMlsProvider::new(conn);
    let epoch = group.epoch().as_u64();
    let msg_out = group
        .create_message(&provider, &bundle.signer, plaintext)
        .map_err(|e| CoreError::Mls(format!("OpenMLS 加密应用消息失败: {e:?}")))?;
    let ciphertext = serialize_mls_out(&msg_out)?;
    Ok((ciphertext, epoch))
}

/// 处理入站 MLS 协议消息的结果。
#[derive(Debug)]
pub enum MlsInboundOutcome {
    /// 解密得到应用消息明文、发送方凭据身份字节与消息所属 Epoch。
    ApplicationMessage {
        sender_identity: Vec<u8>,
        epoch: u64,
        plaintext: Vec<u8>,
    },
    /// 收到并已合并一个 Commit，组进入新 Epoch；`self_removed` 表示本机已被移出群。
    CommitMerged { new_epoch: u64, self_removed: bool },
    /// 收到一条独立 Proposal 并已入队。
    ProposalQueued,
}

/// 从密文字节提取 MLS 协议消息的头部 Epoch（不推进或破坏本地组状态，用于未来 Epoch 缓存判断）。
pub fn peek_mls_message_epoch(mls_bytes: &[u8]) -> CoreResult<u64> {
    let msg_in = MlsMessageIn::tls_deserialize_exact(mls_bytes)
        .map_err(|e| CoreError::Mls(format!("反序列化入站 MLS 消息失败: {e}")))?;
    let proto: ProtocolMessage = msg_in
        .try_into_protocol_message()
        .map_err(|e| CoreError::Mls(format!("报文不是 MLS ProtocolMessage: {e:?}")))?;
    Ok(proto.epoch().as_u64())
}

/// 解密或应用一条入站 MLS 协议消息（应用密文或 Commit）。
pub fn process_mls_message(
    conn: &Connection,
    group: &mut MlsGroup,
    mls_bytes: &[u8],
) -> CoreResult<MlsInboundOutcome> {
    process_mls_message_with_sender_guard(conn, group, mls_bytes, None)
}

/// 处理入站 MLS 消息，并在合并 staged Commit 前校验群主的完整 MLS 身份。
///
/// OpenMLS 已经验证了消息签名，但“签名有效”不等于“有权推进群状态”。
/// 群主设备身份必须由上层从已验证的群记录传入，且必须同时匹配账号和设备，
/// 防止群内其他成员或同账号的另一台设备提交未授权 Commit。
pub fn process_mls_message_from_verified_sender(
    conn: &Connection,
    group: &mut MlsGroup,
    mls_bytes: &[u8],
    expected_sender_identity: &[u8],
) -> CoreResult<MlsInboundOutcome> {
    process_mls_message_with_sender_guard(conn, group, mls_bytes, Some(expected_sender_identity))
}

fn process_mls_message_with_sender_guard(
    conn: &Connection,
    group: &mut MlsGroup,
    mls_bytes: &[u8],
    expected_sender_identity: Option<&[u8]>,
) -> CoreResult<MlsInboundOutcome> {
    let provider = WeiYiMlsProvider::new(conn);
    let msg_in = MlsMessageIn::tls_deserialize_exact(mls_bytes)
        .map_err(|e| CoreError::Mls(format!("反序列化入站 MLS 消息失败: {e}")))?;
    let proto: ProtocolMessage = msg_in
        .try_into_protocol_message()
        .map_err(|e| CoreError::Mls(format!("入站报文不是 MLS 协议消息: {e:?}")))?;
    let msg_epoch = proto.epoch().as_u64();

    // The guarded path must not leave provider-backed MLS bookkeeping behind
    // when a validly signed but unauthorized device sends a staged Commit.
    let guarded = expected_sender_identity.is_some();
    if guarded {
        conn.execute_batch("SAVEPOINT weiyi_mls_sender_guard")?;
    }

    let processed = group.process_message(&provider, proto).map_err(|e| {
        if guarded {
            let _ = conn.execute_batch(
                "ROLLBACK TO weiyi_mls_sender_guard; RELEASE weiyi_mls_sender_guard;",
            );
        }
        CoreError::Mls(format!("OpenMLS 处理消息失败: {e:?}"))
    })?;

    // 提取发送方 BasicCredential 身份字节（在解密校验签名之后）。
    let sender_identity = match processed.credential().credential_type() {
        CredentialType::Basic => BasicCredential::try_from(processed.credential().clone())
            .map(|c| c.identity().to_vec())
            .unwrap_or_default(),
        _ => Vec::new(),
    };

    match processed.into_content() {
        ProcessedMessageContent::ApplicationMessage(app_msg) => {
            if guarded {
                conn.execute_batch("RELEASE weiyi_mls_sender_guard")?;
            }
            Ok(MlsInboundOutcome::ApplicationMessage {
                sender_identity,
                epoch: msg_epoch,
                plaintext: app_msg.into_bytes(),
            })
        }
        ProcessedMessageContent::StagedCommitMessage(staged_commit) => {
            if let Some(expected) = expected_sender_identity {
                if sender_identity.as_slice() != expected {
                    let _ = conn.execute_batch(
                        "ROLLBACK TO weiyi_mls_sender_guard; RELEASE weiyi_mls_sender_guard;",
                    );
                    return Err(CoreError::PermissionDenied(
                        "入站群 Commit 发送设备不是已验证的群主设备，已拒绝合并".into(),
                    ));
                }
            }
            if guarded {
                conn.execute_batch("RELEASE weiyi_mls_sender_guard")?;
            }
            let self_removed = staged_commit.self_removed();
            group
                .merge_staged_commit(&provider, *staged_commit)
                .map_err(|e| CoreError::Mls(format!("合并远端 Commit 失败: {e:?}")))?;
            Ok(MlsInboundOutcome::CommitMerged {
                new_epoch: group.epoch().as_u64(),
                self_removed,
            })
        }
        ProcessedMessageContent::ProposalMessage(proposal) => {
            if guarded {
                conn.execute_batch("RELEASE weiyi_mls_sender_guard")?;
            }
            group
                .store_pending_proposal(provider.storage(), *proposal)
                .map_err(|e| CoreError::Mls(format!("缓存 Proposal 失败: {e:?}")))?;
            Ok(MlsInboundOutcome::ProposalQueued)
        }
        ProcessedMessageContent::ExternalJoinProposalMessage(proposal) => {
            if guarded {
                conn.execute_batch("RELEASE weiyi_mls_sender_guard")?;
            }
            group
                .store_pending_proposal(provider.storage(), *proposal)
                .map_err(|e| CoreError::Mls(format!("缓存外部加入 Proposal 失败: {e:?}")))?;
            Ok(MlsInboundOutcome::ProposalQueued)
        }
        ProcessedMessageContent::OwnPendingCommit => {
            if guarded {
                conn.execute_batch("RELEASE weiyi_mls_sender_guard")?;
            }
            group
                .merge_pending_commit(&provider)
                .map_err(|e| CoreError::Mls(format!("合并本机待提交 Commit 失败: {e:?}")))?;
            Ok(MlsInboundOutcome::CommitMerged {
                new_epoch: group.epoch().as_u64(),
                self_removed: false,
            })
        }
        ProcessedMessageContent::OwnPrivateMessage => {
            if guarded {
                conn.execute_batch("RELEASE weiyi_mls_sender_guard")?;
            }
            Err(CoreError::InvalidState(
                "收到本机自身发出的 MLS 密文回环，已忽略".into(),
            ))
        }
    }
}
