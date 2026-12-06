//! OpenChat 客户端领域核心错误类型定义与稳定 FFI 错误码映射。

use thiserror::Error;
use weiyi_protocol::ProtocolError;

/// OpenChat 客户端领域核心统一错误枚举。
#[derive(Debug, Error)]
pub enum CoreError {
    /// SQLCipher / SQLite 底层存储错误。
    #[error("数据库错误: {0}")]
    Db(#[from] rusqlite::Error),

    /// 共享协议校验错误。
    #[error("协议校验失败: {0}")]
    Protocol(#[from] ProtocolError),

    /// SQLCipher 引擎未激活或密钥校验失败。
    #[error("SQLCipher 加密数据库校验失败: {0}")]
    SqlCipherUnavailable(String),

    /// 数据库密钥错误或文件已损坏。
    #[error("数据库密钥错误或无法解密: {0}")]
    WrongDatabaseKey(String),

    /// 磁盘空间不足或写入受限（对应界面文案“空间不足，尚未保存”）。
    #[error("空间不足，尚未保存: {0}")]
    StorageFull(String),

    /// 设备未设置安全锁屏或系统密钥库不可用（绝不静默降级）。
    #[error("系统安全密钥库不可用: {0}")]
    KeystoreUnavailable(String),

    /// 序列化或反序列化错误。
    #[error("编解码失败: {0}")]
    Codec(String),

    /// OpenMLS 协议处理错误。
    #[error("OpenMLS 协议错误: {0}")]
    Mls(String),

    /// 业务规则或状态机校验失败。
    #[error("业务校验失败: {0}")]
    InvalidState(String),

    /// 权限不足（如非群主执行移除/取消邀请、普通成员越权、群主有成员时退群等）。
    #[error("权限拒绝: {0}")]
    PermissionDenied(String),

    /// 找不到目标实体。
    #[error("目标不存在: {0}")]
    NotFound(String),

    /// 成员人数或预留名额达到 20 人上限。
    #[error("群成员及待处理邀请名额已达上限（20 人）")]
    GroupCapacityReached,

    /// 联系人身份指纹发生变更，需人工重新核验后才能继续发送。
    #[error("对方安全指纹已变更，已暂停自动发送: {0}")]
    IdentityChanged(String),

    /// 群成员列表已变化，草稿/待发消息需用户确认后发送。
    #[error("群成员已变化，请确认发送: {0}")]
    GroupMembershipChanged(String),

    /// 收到过期/已撤销/不匹配受邀者的邀请或签名路由。
    #[error("邀请或签名校验失败: {0}")]
    InvalidInviteOrRoute(String),

    /// 联系人已被拉黑，阻止新私聊。
    #[error("联系人已拉黑，无法发送私聊消息: {0}")]
    ContactBlocked(String),

    /// 网络或驿站传输错误。
    #[error("驿站传输错误: {0}")]
    Transport(String),

    /// 仅用于测试的故障注入触发中止。
    #[error("测试故障点触发中止: {0}")]
    FailpointTriggered(String),
}

pub type CoreResult<T> = Result<T, CoreError>;

impl CoreError {
    /// 判断错误是否为磁盘空间不足。
    pub fn is_storage_full(&self) -> bool {
        match self {
            CoreError::StorageFull(_) => true,
            CoreError::Db(rusqlite::Error::SqliteFailure(err, _)) => {
                err.code == rusqlite::ErrorCode::DiskFull
            }
            _ => false,
        }
    }

    /// 返回面向 FFI / Flutter 客户端的稳定机器可读错误码。
    pub fn stable_code(&self) -> &'static str {
        if self.is_storage_full() {
            return "storage_full";
        }
        match self {
            CoreError::Db(_) => "db_error",
            CoreError::Protocol(ProtocolError::GroupCapacityExceeded { .. })
            | CoreError::GroupCapacityReached => "group_capacity_reached",
            CoreError::Protocol(ProtocolError::RouteVersionRollback { .. }) => {
                "route_version_rollback"
            }
            CoreError::Protocol(ProtocolError::EnvelopeExpired { .. })
            | CoreError::Protocol(ProtocolError::TokenExpired { .. }) => "expired",
            CoreError::Protocol(ProtocolError::ForbiddenScope(_)) => "forbidden_scope",
            CoreError::Protocol(_) => "protocol_error",
            CoreError::SqlCipherUnavailable(_) => "sqlcipher_unavailable",
            CoreError::WrongDatabaseKey(_) => "wrong_database_key",
            CoreError::StorageFull(_) => "storage_full",
            CoreError::KeystoreUnavailable(_) => "keystore_unavailable",
            CoreError::Codec(_) => "codec_error",
            CoreError::Mls(_) => "mls_error",
            CoreError::InvalidState(_) => "invalid_state",
            CoreError::PermissionDenied(_) => "permission_denied",
            CoreError::NotFound(_) => "not_found",
            CoreError::IdentityChanged(_) => "identity_changed",
            CoreError::GroupMembershipChanged(_) => "group_membership_changed",
            CoreError::InvalidInviteOrRoute(_) => "invalid_invite_or_route",
            CoreError::ContactBlocked(_) => "contact_blocked",
            CoreError::Transport(_) => "transport_error",
            CoreError::FailpointTriggered(_) => "failpoint_triggered",
        }
    }
}
