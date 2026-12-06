//! OpenChat C-ABI FFI 绑定层（逐符号匹配 `include/weiyi_ffi.h`）。
//!
//! 安全红线：
//! - 所有 Ed25519 私钥、OpenMLS 会话密钥与 SQLCipher 连接均封闭在不透明 `WeiYiClientHandle` 内部；
//! - Android 经 JNI 从 Keystore 打开数据库，Dart 只持有句柄；非 Android 测试入口才接受十六进制密钥；
//! - 任何 panic 在 FFI 边界通过 `catch_unwind` 拦截并转换为结构化 JSON 错误，绝不跨 C-ABI 展开。

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{Value, json};
use weiyi_core::{
    CoreError, KeystoreSecurityLevel, PrivacySettings, SqlCipherKey,
    StaticMasterKeyProvider, WeiYiClient, WeiYiClientConfig,
};
use weiyi_protocol::{
    ContactTrustState, ConversationKind, MemberRole, MemberState, MessageDeliveryState, ReplicaDeliveryState,
};
use weiyi_protocol::provision::DeviceProvisionBundle;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use zeroize::Zeroize;

/// 静态只读 FFI 版本字符串（NUL 结尾，调用方严禁释放）。
static FFI_VERSION_CSTR: &[u8] = b"0.1.0\0";

#[cfg(target_os = "android")]
mod android;
pub mod mobile;
#[cfg(any(target_os="android", target_os="ios", feature="ios-host", test))]
mod mobile_io;
#[cfg(any(target_os="ios", all(not(target_os="android"), any(feature="ios-host", test))))]
pub mod ios;

/// 不透明客户端句柄（内部以 Mutex 保护单客户端并发 FFI 访问）。
pub struct WeiYiClientHandle {
    client: std::sync::Arc<Mutex<WeiYiClient>>,
    #[cfg(any(target_os = "android", target_os = "ios", feature = "ios-host", test))]
    screen: Mutex<mobile::State>,
    #[cfg(any(target_os = "android", target_os = "ios", feature = "ios-host", test))]
    io: mobile_io::MobileIo,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[derive(Deserialize)]
struct InitConfigJson {
    db_path: String,
    db_key_hex: String,
    #[serde(default)]
    keystore_security_level: Option<String>,
    #[serde(default)]
    allow_insecure_localhost: bool,
    #[serde(default)]
    extra_ca_pem: Option<String>,
}

#[derive(Deserialize)]
struct CommandEnvelope {
    cmd: String,
    #[serde(default)]
    args: Value,
}


fn bundle_from_args(args: &Value) -> Result<Option<DeviceProvisionBundle>, CoreError> {
    if let Some(raw) = args.get("bundle_json").and_then(Value::as_str) {
        return serde_json::from_str(raw)
            .map(Some)
            .map_err(|e| CoreError::InvalidState(format!("解析驿站授权 bundle 失败: {e}")));
    }
    if let Some(bundle) = args.get("bundle") {
        return serde_json::from_value(bundle.clone())
            .map(Some)
            .map_err(|e| CoreError::InvalidState(format!("解析驿站授权 bundle 失败: {e}")));
    }
    Ok(None)
}

fn to_c_string_ptr(s: String) -> *mut c_char {
    let clean = s.replace('\0', " ");
    match CString::new(clean) {
        Ok(c) => c.into_raw(),
        Err(_) => CString::new("{\"ok\":false,\"error\":{\"code\":\"ffi_encoding\",\"message\":\"NUL byte in response\"}}")
            .expect("static valid C string")
            .into_raw(),
    }
}

#[cfg(not(target_os = "ios"))]
fn write_error_out(error_out: *mut *mut c_char, code: &str, message: &str) {
    if !error_out.is_null() {
        let payload = json!({
            "code": code,
            "message": message,
        })
        .to_string();
        unsafe {
            *error_out = to_c_string_ptr(payload);
        }
    }
}

fn json_ok(data: Value) -> String {
    json!({
        "ok": true,
        "data": data,
    })
    .to_string()
}

fn json_err(code: &str, message: &str) -> String {
    json!({
        "ok": false,
        "error": {
            "code": code,
            "message": message,
        }
    })
    .to_string()
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn parse_security_level(
    raw: Option<&str>,
) -> Result<KeystoreSecurityLevel, (&'static str, &'static str)> {
    match raw.unwrap_or("software") {
        "strong_box" | "strongbox" => Ok(KeystoreSecurityLevel::StrongBox),
        "tee" | "trusted_environment" => Ok(KeystoreSecurityLevel::Tee),
        "software" => Ok(KeystoreSecurityLevel::Software),
        "test_memory" => Ok(KeystoreSecurityLevel::TestMemory),
        "unavailable" => Err((
            "keystore_unavailable",
            "设备未启用安全锁屏或系统密钥库不可用，OpenChat 拒绝静默降级为弱保护",
        )),
        _ => Ok(KeystoreSecurityLevel::Software),
    }
}

/// 返回 FFI 接口协议版本字符串（静态只读内存，调用方不得释放）。
#[unsafe(no_mangle)]
pub extern "C" fn weiyi_ffi_version() -> *const c_char {
    FFI_VERSION_CSTR.as_ptr() as *const c_char
}

/// 初始化 OpenChat 客户端核心并打开 SQLCipher 加密数据库。
#[unsafe(no_mangle)]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub extern "C" fn weiyi_core_init(
    config_json: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut WeiYiClientHandle {
    if !error_out.is_null() {
        unsafe {
            *error_out = ptr::null_mut();
        }
    }
    let result = catch_unwind(AssertUnwindSafe(
        || -> Result<*mut WeiYiClientHandle, (&'static str, String)> {
            if config_json.is_null() {
                return Err(("invalid_args", "config_json 不能为空指针".into()));
            }
            let raw_cfg = unsafe { CStr::from_ptr(config_json) }
                .to_str()
                .map_err(|_| ("invalid_utf8", "config_json 不是合法 UTF-8".to_string()))?;

            let mut parsed: InitConfigJson = serde_json::from_str(raw_cfg)
                .map_err(|e| ("invalid_json", format!("解析 config_json 失败: {e}")))?;

            let level = parse_security_level(parsed.keystore_security_level.as_deref())
                .map_err(|(c, m)| (c, m.to_string()))?;

            let db_key = SqlCipherKey::from_hex(&parsed.db_key_hex)
                .map_err(|e| (e.stable_code(), e.to_string()))?;
            // 立即清零临时 hex 缓冲，不在堆上滞留明文密钥
            parsed.db_key_hex.zeroize();

            let key_provider = StaticMasterKeyProvider::new(db_key, level);
            let mut cfg = WeiYiClientConfig::new(parsed.db_path, parsed.allow_insecure_localhost);
            if let Some(pem) = parsed.extra_ca_pem {
                cfg.extra_ca_pem = Some(pem.into_bytes());
            }

            let client = WeiYiClient::open(cfg, &key_provider)
                .map_err(|e| (e.stable_code(), e.to_string()))?;

            let client = std::sync::Arc::new(Mutex::new(client));
            #[cfg(any(target_os = "android", target_os = "ios", feature = "ios-host", test))]
            let io = mobile_io::MobileIo::new(client.clone())
                .map_err(|e| ("io_unavailable", e.to_string()))?;
            let handle = Box::new(WeiYiClientHandle {
                client,
                #[cfg(any(target_os = "android", target_os = "ios", feature = "ios-host", test))]
                io,
                #[cfg(any(target_os = "android", target_os = "ios", feature = "ios-host", test))]
                screen: Mutex::new(mobile::State::default()),
            });
            Ok(Box::into_raw(handle))
        },
    ));

    match result {
        Ok(Ok(ptr)) => ptr,
        Ok(Err((code, msg))) => {
            write_error_out(error_out, code, &msg);
            ptr::null_mut()
        }
        Err(_) => {
            write_error_out(error_out, "ffi_panic", "初始化核心时发生未预期异常");
            ptr::null_mut()
        }
    }
}

/// 统一同步命令与查询分发接口。
#[unsafe(no_mangle)]
pub extern "C" fn weiyi_core_dispatch_json(
    handle: *mut WeiYiClientHandle,
    command_json: *const c_char,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| -> String {
        if handle.is_null() {
            return json_err("invalid_handle", "WeiYiClientHandle 不能为空指针");
        }
        if command_json.is_null() {
            return json_err("invalid_args", "command_json 不能为空指针");
        }
        let raw_cmd = match unsafe { CStr::from_ptr(command_json) }.to_str() {
            Ok(s) => s,
            Err(_) => return json_err("invalid_utf8", "command_json 不是合法 UTF-8"),
        };
        let env: CommandEnvelope = match serde_json::from_str(raw_cmd) {
            Ok(v) => v,
            Err(e) => return json_err("invalid_json", &format!("解析命令 JSON 失败: {e}")),
        };

        let h = unsafe { &*handle };
        let mut guard = match h.client.lock() {
            Ok(g) => g,
            Err(_) => return json_err("lock_poisoned", "客户端核心锁状态异常"),
        };

        match dispatch_command(&mut guard, &env.cmd, &env.args) {
            Ok(data) => json_ok(data),
            Err(err) => json_err(err.stable_code(), &err.to_string()),
        }
    }));

    match result {
        Ok(resp) => to_c_string_ptr(resp),
        Err(_) => to_c_string_ptr(json_err("ffi_panic", "核心执行命令时发生未预期异常")),
    }
}

/// 非阻塞拉取最多 `max_events` 条脱敏领域事件（严禁含私钥与通知明文正文）。
#[unsafe(no_mangle)]
pub extern "C" fn weiyi_core_poll_events_json(
    handle: *mut WeiYiClientHandle,
    max_events: u32,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| -> String {
        if handle.is_null() {
            return json_err("invalid_handle", "WeiYiClientHandle 不能为空指针");
        }
        let h = unsafe { &*handle };
        let mut guard = match h.client.lock() {
            Ok(g) => g,
            Err(_) => return json_err("lock_poisoned", "客户端核心锁状态异常"),
        };
        let limit = (max_events as usize).clamp(1, 256);
        let events = guard.poll_events(limit);
        json!({
            "ok": true,
            "events": events,
        })
        .to_string()
    }));

    match result {
        Ok(resp) => to_c_string_ptr(resp),
        Err(_) => to_c_string_ptr(json_err("ffi_panic", "拉取领域事件时发生未预期异常")),
    }
}

/// 释放由 `weiyi_core_*` 返回的 UTF-8 C 字符串内存。允许传入 NULL。
#[unsafe(no_mangle)]
pub extern "C" fn weiyi_core_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            drop(CString::from_raw(ptr));
        }
    }
}

/// 执行 SQLCipher WAL checkpoint、安全清零内存密钥并销毁句柄。允许传入 NULL。
#[unsafe(no_mangle)]
pub extern "C" fn weiyi_core_shutdown(handle: *mut WeiYiClientHandle) {
    if !handle.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let boxed = unsafe { Box::from_raw(handle) };
            #[cfg(any(target_os="android", target_os="ios", feature="ios-host", test))]
            if let Ok(mut client) = boxed.client.lock() {client.interrupt_io();}
            #[cfg(any(target_os="android", target_os="ios", feature="ios-host", test))]
            drop(boxed.io);
            if let Ok(lock) = std::sync::Arc::try_unwrap(boxed.client) {
                if let Ok(client) = lock.into_inner() { let _ = client.close(); }
            }
        }));
    }
}

// =========================================================================
// 命令路由与与 Flutter Android 客户端对齐的 JSON 视图格式化
// =========================================================================

fn arg_str<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = args.get(*k).and_then(|v| v.as_str()) {
            return Some(s);
        }
    }
    None
}

fn require_str<'a>(args: &'a Value, keys: &[&str]) -> Result<&'a str, CoreError> {
    arg_str(args, keys)
        .ok_or_else(|| CoreError::InvalidState(format!("缺少必填字符串参数: {}", keys.join(" / "))))
}

fn format_identity_json(id: &weiyi_core::IdentityView) -> Value {
    json!({
        "identity_id": id.identity_id,
        "account_id": id.identity_id,
        "device_id": id.device_id,
        "display_name": id.display_name,
        "nickname": id.display_name,
        "identity_pubkey_b64": id.identity_pubkey_b64,
        "identity_fingerprint": id.identity_fingerprint,
        "safety_fingerprint": id.safety_fingerprint,
        "route_version": id.route_version,
        "keystore_security_level": id.keystore_security_level,
        "created_at_ms": id.created_at_ms,
    })
}

fn format_contact_json(c: &weiyi_core::ContactView) -> Value {
    let trust_str = match c.trust_state {
        ContactTrustState::Verified => "verified",
        ContactTrustState::IdentityChanged => "identity_changed",
        ContactTrustState::Blocked => "blocked",
    };
    json!({
        "identity_id": c.identity_id,
        "contact_id": c.identity_id,
        "device_id": c.device_id,
        "display_name": c.display_name,
        "nickname": c.display_name,
        "identity_pubkey_b64": c.identity_pubkey_b64,
        "identity_fingerprint": c.identity_fingerprint,
        "safety_fingerprint": c.safety_fingerprint,
        "trust_state": trust_str,
        "verification_state": trust_str,
        "blocked": c.trust_state == ContactTrustState::Blocked,
        "pending_new_safety_fingerprint": c.pending_new_safety_fingerprint,
        "direct_conversation_id": c.direct_conversation_id,
        "conversation_id": c.direct_conversation_id,
        "relay_endpoints": [],
        "created_at_ms": c.created_at_ms,
        "added_at_ms": c.created_at_ms,
    })
}

fn format_relay_json(r: &weiyi_core::RelayStatusView) -> Value {
    let health_status = match r.last_healthy {
        Some(true) => "healthy",
        Some(false) => "unreachable",
        None => "unknown",
    };
    json!({
        "relay_id": r.relay_id,
        "base_url": r.base_url,
        "display_name": r.relay_id,
        "mailbox_handle": r.mailbox_handle,
        "priority": r.priority,
        "is_default_recommended": r.is_default_recommended,
        "enabled": r.enabled,
        "last_healthy": r.last_healthy,
        "health_status": health_status,
        "sync_state": if r.last_healthy == Some(true) { "synced" } else { "idle" },
        "last_checked_ms": r.last_checked_ms,
        "last_checked_at_ms": r.last_checked_ms,
        "last_error": r.last_error,
        "error_detail": r.last_error,
    })
}

fn format_message_json(client: &WeiYiClient, m: &weiyi_core::MessageView) -> Value {
    let detail_opt = if m.is_outgoing && !m.is_system {
        client.get_message_delivery_detail(&m.message_id).ok()
    } else {
        None
    };
    let replicas: Vec<Value> = detail_opt
        .as_ref()
        .map(|d| {
            d.relay_replicas
                .iter()
                .map(|rep| {
                    let st = match rep.status.as_str() {
                        "accepted" => "accepted",
                        "expired" => "expired",
                        "failed_retryable" | "failed_permanent" => "failed",
                        _ => "pending",
                    };
                    json!({
                        "relay_id": rep.relay_id,
                        "relay_label": rep.relay_base_url,
                        "state": st,
                        "accepted_at_ms": rep.accepted_at_ms,
                        "expires_at_ms": rep.effective_expires_at_ms,
                        "error_detail": rep.last_error,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let snapshots: Vec<Value> = detail_opt
        .as_ref()
        .map(|d| {
            d.recipients
                .iter()
                .map(|s| {
                    let st = match s.state {
                        ReplicaDeliveryState::Pending => "pending",
                        ReplicaDeliveryState::RelayAccepted => "relay_accepted",
                        ReplicaDeliveryState::DeviceDelivered => "device_delivered",
                        ReplicaDeliveryState::RetryableFailure => "retryable_failure",
                        ReplicaDeliveryState::ExpiredUnconfirmed => "expired_unconfirmed",
                    };
                    json!({
                        "identity_id": s.identity_id,
                        "member_account_id": s.identity_id,
                        "member_nickname": s.display_name,
                        "display_name": s.display_name,
                        "device_id": s.device_id,
                        "state": st,
                        "state_label": s.state_label,
                        "updated_at_ms": s.updated_at_ms,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let delivery_str = match m.delivery_state {
        MessageDeliveryState::Pending => "pending",
        MessageDeliveryState::RelayAccepted => "relay_accepted",
        MessageDeliveryState::DeviceDelivered => "device_delivered",
        MessageDeliveryState::RetryableFailure => "retryable_failure",
        MessageDeliveryState::ExpiredUnconfirmed => "expired_unconfirmed",
        MessageDeliveryState::StorageFull => "storage_full",
    };

    json!({
        "seq": m.seq,
        "message_id": m.message_id,
        "conversation_id": m.conversation_id,
        "conversation_kind": m.conversation_kind,
        "kind": if m.is_system { "system_event" } else { "text" },
        "sender_id": m.sender_identity_id,
        "sender_identity_id": m.sender_identity_id,
        "sender_device_id": m.sender_device_id,
        "sender_name": m.sender_display_name,
        "sender_display_name": m.sender_display_name,
        "is_outgoing": m.is_outgoing,
        "is_system": m.is_system,
        "epoch": m.epoch,
        "body": m.body,
        "delivery_state": delivery_str,
        "delivery_status": delivery_str,
        "delivery_label": m.delivery_label,
        "delivered_count": m.delivered_count,
        "total_recipients": m.total_recipients,
        "can_cancel": m.can_cancel,
        "can_cancel_before_send": m.can_cancel,
        "can_resend_as_new": m.can_resend_as_new,
        "expires_at_ms": m.expires_at_ms,
        "created_at_ms": m.created_at_ms,
        "replicas": replicas,
        "recipient_snapshots": snapshots,
    })
}

fn format_conversation_json(client: &WeiYiClient, c: &weiyi_core::ConversationSummary) -> Value {
    let draft_text = client.get_draft(&c.conversation_id).unwrap_or_default();
    let (peer_blocked, fp_changed) = c
        .peer_identity_id
        .as_deref()
        .and_then(|pid| client.get_contact(pid).ok().flatten())
        .map(|ct| {
            (
                ct.trust_state == ContactTrustState::Blocked,
                ct.trust_state == ContactTrustState::IdentityChanged,
            )
        })
        .unwrap_or((false, false));

    let (is_owner, pending_invite_count) = c
        .group_id
        .as_deref()
        .and_then(|gid| client.get_group_detail(gid).ok())
        .map(|g| (g.is_local_owner, g.pending_invite_count))
        .unwrap_or((false, 0));

    let member_state_str = if c.needs_reinvite {
        "epoch_gap_unrecoverable"
    } else {
        match c.local_member_state {
            Some(MemberState::LeavePending) => "leave_pending",
            Some(MemberState::Left) => "left",
            Some(MemberState::Removed) => "removed",
            _ => "active",
        }
    };
    let kind_str = match c.kind {
        ConversationKind::Direct => "direct",
        ConversationKind::Group => "group",
    };

    json!({
        "conversation_id": c.conversation_id,
        "kind": kind_str,
        "type": kind_str,
        "conversation_type": kind_str,
        "title": c.title,
        "peer_identity_id": c.peer_identity_id,
        "peer_contact_id": c.peer_identity_id,
        "group_id": c.group_id,
        "current_epoch": c.current_epoch,
        "member_version": c.current_epoch,
        "unread_count": c.unread_count,
        "last_message_preview": c.last_message_preview,
        "last_sender_name": if c.last_sender_name.is_empty() { Value::Null } else { Value::String(c.last_sender_name.clone()) },
        "last_activity_ms": c.last_activity_ms,
        "updated_at_ms": c.last_activity_ms,
        "draft_text": draft_text,
        "draft_preview": c.draft_preview,
        "member_count": c.active_member_count.unwrap_or(2),
        "active_member_count": c.active_member_count,
        "pending_invite_count": pending_invite_count,
        "is_owner": is_owner,
        "peer_blocked": peer_blocked,
        "fingerprint_changed": fp_changed,
        "group_membership_state": member_state_str,
        "local_member_state": c.local_member_state,
        "membership_change_unconfirmed": c.membership_change_unconfirmed,
        "member_changed_since_draft": c.membership_change_unconfirmed,
        "needs_reinvite": c.needs_reinvite,
    })
}

fn format_group_detail_json(client: &WeiYiClient, g: &weiyi_core::GroupDetailView) -> Value {
    let my_id = client
        .get_identity()
        .ok()
        .flatten()
        .map(|i| i.identity_id)
        .unwrap_or_default();
    let membership_str = if g.needs_reinvite {
        "epoch_gap_unrecoverable"
    } else {
        match g.local_member_state {
            MemberState::Active => "active",
            MemberState::LeavePending => "leave_pending",
            MemberState::Left => "left",
            MemberState::Removed => "removed",
        }
    };
    let active_members: Vec<Value> = g
        .members
        .iter()
        .filter(|m| matches!(m.state, MemberState::Active | MemberState::LeavePending))
        .map(|m| {
            json!({
                "identity_id": m.identity_id,
                "account_id": m.identity_id,
                "device_id": m.device_id,
                "display_name": m.display_name,
                "nickname": m.display_name,
                "safety_fingerprint": m.safety_fingerprint,
                "role": m.role,
                "is_owner": m.role == MemberRole::Owner,
                "is_self": m.identity_id == my_id,
                "state": m.state,
                "joined_epoch": m.joined_epoch,
                "joined_at_ms": m.joined_epoch,
            })
        })
        .collect();
    let historical_members: Vec<Value> = g
        .members
        .iter()
        .filter(|m| matches!(m.state, MemberState::Left | MemberState::Removed))
        .map(|m| {
            json!({
                "identity_id": m.identity_id,
                "account_id": m.identity_id,
                "display_name": m.display_name,
                "nickname": m.display_name,
                "state": m.state,
            })
        })
        .collect();
    let pending: Vec<Value> = g
        .pending_invites
        .iter()
        .map(|inv| {
            json!({
                "invite_id": inv.invite_id,
                "target_account_id": inv.peer_identity_id,
                "peer_identity_id": inv.peer_identity_id,
                "target_nickname": inv.peer_display_name,
                "peer_display_name": inv.peer_display_name,
                "created_at_ms": inv.created_at_ms,
                "expires_at_ms": inv.expires_at_ms,
                "state": inv.state,
            })
        })
        .collect();

    json!({
        "group_id": g.group_id,
        "conversation_id": g.conversation_id,
        "group_name": g.group_name,
        "name": g.group_name,
        "owner_identity_id": g.owner_identity_id,
        "owner_account_id": g.owner_identity_id,
        "is_local_owner": g.is_local_owner,
        "is_self_owner": g.is_local_owner,
        "current_epoch": g.current_epoch,
        "epoch": g.current_epoch,
        "local_member_state": membership_str,
        "membership_state": membership_str,
        "can_send": g.can_send,
        "can_leave": g.can_leave,
        "leave_disabled_reason": g.leave_disabled_reason,
        "needs_reinvite": g.needs_reinvite,
        "active_member_count": g.active_member_count,
        "pending_invite_count": g.pending_invite_count,
        "max_members": g.max_members,
        "members": active_members,
        "historical_members": historical_members,
        "pending_invites": pending,
    })
}

/// 纵深防护：群命令既接受 `group_id`（`grp_*`），也兼容调用方误传 `conversation_id`（`conv_grp_*`）并自动反查。
fn resolve_group_id(client: &WeiYiClient, raw_id: &str) -> Result<String, CoreError> {
    if client.get_group_detail(raw_id).is_ok() {
        return Ok(raw_id.to_string());
    }
    if let Ok(convs) = client.list_conversations(500, 0) {
        if let Some(gid) = convs
            .into_iter()
            .find(|c| c.conversation_id == raw_id)
            .and_then(|c| c.group_id)
        {
            return Ok(gid);
        }
    }
    Err(CoreError::NotFound(format!("群不存在: {raw_id}")))
}

fn dispatch_command(
    client: &mut WeiYiClient,
    cmd: &str,
    args: &Value,
) -> Result<Value, CoreError> {
    match cmd {
        // --- 身份与设备 ---
        "get_identity" => {
            let id = client.get_identity()?;
            Ok(json!({
                "identity": id.as_ref().map(format_identity_json),
            }))
        }
        "create_identity" => {
            let name = require_str(args, &["display_name", "nickname"])?;
            let id = client.create_identity(name)?;
            Ok(json!({ "identity": format_identity_json(&id) }))
        }
        "update_display_name" => {
            let name = require_str(args, &["display_name", "nickname"])?;
            let id = client.update_display_name(name)?;
            Ok(json!({ "identity": format_identity_json(&id) }))
        }

        // --- 驿站管理与健康 ---
        "list_relays" => {
            let relays: Vec<Value> = client
                .list_relays()?
                .iter()
                .map(format_relay_json)
                .collect();
            Ok(json!({ "relays": relays }))
        }
        "upsert_relay" => {
            let b = bundle_from_args(args)?.ok_or_else(|| CoreError::InvalidState("需要导入节点签发给本设备的授权配置，单独的地址不授予收件权".into()))?;
            let priority = args.get("priority").and_then(|v|v.as_u64()).unwrap_or(0);
            let priority = u8::try_from(priority).map_err(|_|CoreError::InvalidState("节点优先级不合法".into()))?;
            let st = client.import_device_provision(b,priority)?;
            Ok(json!({ "relay": format_relay_json(&st) }))
        }
        "set_relay_enabled" => {
            let relay_id = require_str(args, &["relay_id"])?;
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .ok_or_else(|| CoreError::InvalidState("缺少布尔参数 enabled".into()))?;
            let st = client.set_relay_enabled(relay_id, enabled)?;
            Ok(json!({ "relay": format_relay_json(&st) }))
        }
        "remove_relay" => {
            let relay_id = require_str(args, &["relay_id"])?;
            let removed = client.remove_relay(relay_id)?;
            Ok(json!({ "removed": removed }))
        }
        "check_relay_health" => {
            let relay_id = arg_str(args, &["relay_id"]);
            let list = client.check_relay_health(relay_id)?;
            let relays: Vec<Value> = list.iter().map(format_relay_json).collect();
            let single = relay_id
                .and_then(|id| list.iter().find(|r| r.relay_id == id))
                .map(format_relay_json);
            Ok(json!({ "relay": single, "relays": relays }))
        }
        "publish_relay_route_update" => {
            let new_version = client.publish_relay_route_update()?;
            Ok(json!({ "route_version": new_version }))
        }

        // --- 首次加友与联系人 ---
        "create_contact_invite" => {
            let ttl_secs = args.get("ttl_secs").and_then(|v| v.as_u64());
            let inv = client.create_contact_invite(ttl_secs, None)?;
            Ok(json!({
                "invite": {
                    "invite_id": inv.invite_id,
                    "invite_code": inv.invite_code,
                    "token": inv.invite_code,
                    "safety_fingerprint": inv.safety_fingerprint,
                    "relay_summary": inv.relay_summary,
                    "expires_at_ms": inv.expires_at_ms,
                }
            }))
        }
        "preview_contact_invite" => {
            let code = require_str(args, &["invite_code", "raw_token"])?;
            let local_fp = client.get_identity()?.map(|i| i.safety_fingerprint);
            let trimmed = code.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                return Ok(json!({
                    "status": "external_url_blocked",
                    "error_message": "OpenChat 邀请仅支持专用口令，严禁打开外部网址",
                    "local_fingerprint": local_fp,
                }));
            }
            match client.preview_contact_invite(trimmed) {
                Ok(p) => {
                    let status = if p.is_expired {
                        "expired"
                    } else if p.already_consumed {
                        "already_used"
                    } else {
                        "valid"
                    };
                    Ok(json!({
                        "status": status,
                        "invite_id": p.invite_id,
                        "inviter_display_name": p.inviter_display_name,
                        "peer_nickname": p.inviter_display_name,
                        "inviter_identity_id": p.inviter_identity_id,
                        "inviter_device_id": p.inviter_device_id,
                        "identity_fingerprint": p.identity_fingerprint,
                        "safety_fingerprint": p.safety_fingerprint,
                        "peer_fingerprint": p.safety_fingerprint,
                        "local_fingerprint": local_fp,
                        "relay_urls": p.relay_urls,
                        "relay_summary": p.relay_urls,
                        "expires_at_ms": p.expires_at_ms,
                        "is_expired": p.is_expired,
                        "already_consumed": p.already_consumed,
                        "already_contact": p.already_contact,
                        "fingerprint_changed": p.fingerprint_changed,
                    }))
                }
                Err(e) => Ok(json!({
                    "status": "invalid_format",
                    "error_message": e.to_string(),
                    "local_fingerprint": local_fp,
                })),
            }
        }
        "send_contact_request" => {
            let code = require_str(args, &["invite_code", "raw_token"])?;
            let inv = client.send_contact_request(code)?;
            // 需联网等待对方确认，绝不提前标为“已验证”
            Ok(json!({
                "invite": inv,
                "contact": {
                    "contact_id": inv.peer_identity_id.clone().unwrap_or_default(),
                    "identity_id": inv.peer_identity_id.clone().unwrap_or_default(),
                    "nickname": inv.peer_display_name.clone().unwrap_or_default(),
                    "safety_fingerprint": inv.safety_fingerprint.clone().unwrap_or_default(),
                    "verification_state": "waiting_connection",
                    "blocked": false,
                    "relay_endpoints": [],
                    "added_at_ms": inv.created_at_ms,
                }
            }))
        }
        "list_pending_invites" => {
            let list = client.list_pending_invites()?;
            let invites: Vec<Value> = list
                .iter()
                .map(|i| {
                    let ui_kind = if i.kind == "group_incoming" {
                        "group_invite"
                    } else {
                        "contact_confirmation"
                    };
                    json!({
                        "invite_id": i.invite_id,
                        "request_id": i.invite_id,
                        "kind": ui_kind,
                        "raw_kind": i.kind,
                        "group_id": i.group_id,
                        "group_name": i.group_name,
                        "peer_identity_id": i.peer_identity_id,
                        "peer_display_name": i.peer_display_name,
                        "from_nickname": i.peer_display_name.clone().unwrap_or_default(),
                        "safety_fingerprint": i.safety_fingerprint,
                        "from_fingerprint": i.safety_fingerprint.clone().unwrap_or_default(),
                        "state": i.state,
                        "created_at_ms": i.created_at_ms,
                        "expires_at_ms": i.expires_at_ms,
                    })
                })
                .collect();
            Ok(json!({ "invites": invites, "requests": invites }))
        }
        "accept_contact_request" => {
            let invite_id = require_str(args, &["invite_id", "request_id"])?;
            let ct = client.accept_contact_request(invite_id)?;
            Ok(json!({ "contact": format_contact_json(&ct) }))
        }
        "reject_contact_request" => {
            let invite_id = require_str(args, &["invite_id", "request_id"])?;
            client.reject_contact_request(invite_id)?;
            Ok(json!({ "rejected": true }))
        }
        "list_contacts" => {
            let contacts: Vec<Value> = client
                .list_contacts()?
                .iter()
                .map(format_contact_json)
                .collect();
            Ok(json!({ "contacts": contacts }))
        }
        "verify_contact_fingerprint" => {
            let identity_id = require_str(args, &["identity_id", "contact_id"])?;
            let expected = match arg_str(args, &["expected_fingerprint", "safety_fingerprint"]) {
                Some(fp) => fp.to_string(),
                None => {
                    let ct = client
                        .get_contact(identity_id)?
                        .ok_or_else(|| CoreError::NotFound(identity_id.to_string()))?;
                    ct.pending_new_safety_fingerprint
                        .unwrap_or(ct.safety_fingerprint)
                }
            };
            let ct = client.verify_contact_fingerprint(identity_id, &expected)?;
            Ok(json!({ "contact": format_contact_json(&ct) }))
        }
        "block_contact" => {
            let identity_id = require_str(args, &["identity_id", "contact_id"])?;
            let ct = client.block_contact(identity_id)?;
            Ok(json!({ "contact": format_contact_json(&ct) }))
        }
        "unblock_contact" => {
            let identity_id = require_str(args, &["identity_id", "contact_id"])?;
            let ct = client.unblock_contact(identity_id)?;
            Ok(json!({ "contact": format_contact_json(&ct) }))
        }
        "delete_contact" => {
            let identity_id = require_str(args, &["identity_id", "contact_id"])?;
            client.delete_contact(identity_id)?;
            Ok(json!({ "deleted": true }))
        }

        // --- 会话、分页、草稿、发消息与本地搜索 ---
        "get_conversation" => {
            let id=require_str(args,&["conversation_id"])?;
            let model=client.get_conversation(id)?;
            if args["compact"]==true {return Ok(json!({"conversation":model}));}
            let c=model.as_ref().map(|row|format_conversation_json(client,row));
            Ok(json!({"conversation":c}))
        }
        "get_message" => {
            let id=require_str(args,&["message_id"])?;
            let m=client.get_message_view(id)?.as_ref().map(|row|format_message_json(client,row));
            Ok(json!({"message":m}))
        }
        "list_conversations" => {
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(200) as usize;
            let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let list = client.list_conversations(limit, offset)?;
            if args["compact"]==true {return Ok(json!({"conversations":list}));}
            let convs: Vec<Value> = list
                .iter()
                .map(|c| format_conversation_json(client, c))
                .collect();
            Ok(json!({ "conversations": convs }))
        }
        "get_messages" => {
            let conv_id = require_str(args, &["conversation_id"])?;
            let before_seq = args.get("before_seq").and_then(|v| v.as_i64()).or_else(|| {
                args.get("before_cursor")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<i64>().ok())
            });
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(40) as usize;
            let page = client.get_messages(conv_id, before_seq, limit)?;
            if args["compact"]==true {
                return Ok(json!({"conversation_id":conv_id,"messages":page.items,
                    "oldest_seq":page.oldest_seq,"next_before_cursor":page.oldest_seq.map(|c|c.to_string()),"has_more":page.has_more}));
            }
            let msgs: Vec<Value> = page
                .items
                .iter()
                .map(|m| format_message_json(client, m))
                .collect();
            let next_cursor = page.oldest_seq.map(|s| s.to_string());
            Ok(json!({
                "conversation_id": page.conversation_id,
                "messages": msgs,
                "items": msgs,
                "oldest_seq": page.oldest_seq,
                "next_before_cursor": next_cursor,
                "has_more": page.has_more,
            }))
        }
        "get_message_delivery_detail" => {
            let msg_id = require_str(args, &["message_id"])?;
            let detail = client.get_message_delivery_detail(msg_id)?;
            Ok(serde_json::to_value(detail).map_err(|e| CoreError::Codec(e.to_string()))?)
        }
        "send_text_message" => {
            let conv_id = require_str(args, &["conversation_id"])?;
            let body = require_str(args, &["body"])?;
            let confirm = args
                .get("confirm_membership_change")
                .or_else(|| args.get("confirm_member_change"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let msg = client.send_text_message(conv_id, body, confirm)?;
            Ok(json!({
                "message": format_message_json(client, &msg),
                "requires_member_change_confirmation": false,
            }))
        }
        "cancel_pending_message" => {
            let msg_id = require_str(args, &["message_id"])?;
            client.cancel_pending_message(msg_id)?;
            Ok(json!({ "cancelled": true }))
        }
        "resend_expired_message" => {
            let msg_id = require_str(args, &["message_id", "original_message_id"])?;
            let msg = client.resend_expired_message(msg_id)?;
            Ok(json!({ "message": format_message_json(client, &msg) }))
        }
        "delete_local_message" => {
            let msg_id = require_str(args, &["message_id"])?;
            client.delete_local_message(msg_id)?;
            Ok(json!({ "deleted_locally": true }))
        }
        "mark_conversation_read" => {
            let conv_id = require_str(args, &["conversation_id"])?;
            client.mark_conversation_read(conv_id)?;
            Ok(json!({ "marked": true }))
        }
        "save_draft" => {
            let conv_id = require_str(args, &["conversation_id"])?;
            let body = arg_str(args, &["body", "draft_text"]).unwrap_or("");
            client.save_draft(conv_id, body)?;
            Ok(json!({ "saved": true }))
        }
        "get_draft" => {
            let conv_id = require_str(args, &["conversation_id"])?;
            let body = client.get_draft(conv_id)?;
            Ok(json!({ "body": body, "draft_text": body }))
        }
        "search_local_messages" => {
            let query = require_str(args, &["query"])?;
            let conv_id = arg_str(args, &["conversation_id"]);
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
            let msgs = client.search_local_messages(query, conv_id, limit)?;
            let convs = client.list_conversations(500, 0)?;
            let hits: Vec<Value> = msgs
                .iter()
                .map(|m| {
                    let title = convs
                        .iter()
                        .find(|c| c.conversation_id == m.conversation_id)
                        .map(|c| c.title.clone())
                        .unwrap_or_default();
                    json!({
                        "conversation_id": m.conversation_id,
                        "conversation_title": title,
                        "is_group": m.conversation_kind == ConversationKind::Group,
                        "message_id": m.message_id,
                        "sender_name": m.sender_display_name,
                        "snippet": m.body,
                        "created_at_ms": m.created_at_ms,
                    })
                })
                .collect();
            let items: Vec<Value> = msgs
                .iter()
                .map(|m| format_message_json(client, m))
                .collect();
            Ok(json!({ "hits": hits, "items": items }))
        }

        // --- 群聊与 20 人上限管理 ---
        "create_group" => {
            let name = require_str(args, &["group_name", "name"])?;
            let ids_val = args
                .get("invitee_identity_ids")
                .or_else(|| args.get("member_contact_ids"))
                .and_then(|v| v.as_array());
            let invitees: Vec<String> = ids_val
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let detail = client.create_group(name, &invitees)?;
            let conv = client
                .list_conversations(500, 0)?
                .into_iter()
                .find(|c| c.conversation_id == detail.conversation_id)
                .map(|c| format_conversation_json(client, &c));
            Ok(json!({
                "group": format_group_detail_json(client, &detail),
                "conversation": conv,
            }))
        }
        "get_group_detail" => {
            let raw_id = require_str(args, &["group_id", "conversation_id"])?;
            let group_id = resolve_group_id(client, raw_id)?;
            let detail = client.get_group_detail(&group_id)?;
            Ok(json!({ "group": format_group_detail_json(client, &detail) }))
        }
        "invite_to_group" => {
            let raw_id = require_str(args, &["group_id", "conversation_id"])?;
            let group_id = resolve_group_id(client, raw_id)?;
            if let Some(single_id) = arg_str(args, &["invitee_identity_id", "contact_id"]) {
                let inv = client.invite_to_group(&group_id, single_id)?;
                Ok(json!({ "invite": inv }))
            } else if let Some(arr) = args.get("contact_ids").and_then(|v| v.as_array()) {
                let mut created = Vec::new();
                for v in arr {
                    if let Some(id) = v.as_str() {
                        created.push(client.invite_to_group(&group_id, id)?);
                    }
                }
                Ok(json!({ "invites": created }))
            } else {
                Err(CoreError::InvalidState(
                    "invite_to_group 缺少 invitee_identity_id 或 contact_ids".into(),
                ))
            }
        }
        "cancel_group_invite" => {
            let raw_id = require_str(args, &["group_id", "conversation_id"])?;
            let group_id = resolve_group_id(client, raw_id)?;
            let invite_id = require_str(args, &["invite_id"])?;
            client.cancel_group_invite(&group_id, invite_id)?;
            Ok(json!({ "cancelled": true }))
        }
        "accept_group_invite" => {
            let invite_id = require_str(args, &["invite_id", "request_id"])?;
            let group_id = match arg_str(args, &["group_id"]) {
                Some(g) => g.to_string(),
                None => client
                    .list_pending_invites()?
                    .into_iter()
                    .find(|i| i.invite_id == invite_id)
                    .and_then(|i| i.group_id)
                    .ok_or_else(|| CoreError::NotFound(format!("未找到群邀请: {invite_id}")))?,
            };
            let inv = client.accept_group_invite(&group_id, invite_id)?;
            Ok(json!({ "invite": inv }))
        }
        "reject_group_invite" => {
            let invite_id = require_str(args, &["invite_id", "request_id"])?;
            let group_id = match arg_str(args, &["group_id"]) {
                Some(g) => g.to_string(),
                None => client
                    .list_pending_invites()?
                    .into_iter()
                    .find(|i| i.invite_id == invite_id)
                    .and_then(|i| i.group_id)
                    .ok_or_else(|| CoreError::NotFound(format!("未找到群邀请: {invite_id}")))?,
            };
            client.reject_group_invite(&group_id, invite_id)?;
            Ok(json!({ "rejected": true }))
        }
        "remove_group_member" => {
            let raw_id = require_str(args, &["group_id", "conversation_id"])?;
            let group_id = resolve_group_id(client, raw_id)?;
            let target_id = require_str(args, &["target_identity_id", "target_account_id"])?;
            let detail = client.remove_group_member(&group_id, target_id)?;
            Ok(json!({ "group": format_group_detail_json(client, &detail) }))
        }
        "request_leave_group" => {
            let raw_id = require_str(args, &["group_id", "conversation_id"])?;
            let group_id = resolve_group_id(client, raw_id)?;
            let detail = client.request_leave_group(&group_id)?;
            Ok(json!({ "group": format_group_detail_json(client, &detail) }))
        }

        // --- 同步与隐私设置 ---
        "sync_now" => {
            let report = client.sync_now()?;
            Ok(serde_json::to_value(report).map_err(|e| CoreError::Codec(e.to_string()))?)
        }
        "set_offline_mode" => {
            let offline = args
                .get("offline")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            client.set_offline_mode(offline);
            Ok(json!({ "offline": offline }))
        }
        "get_sync_status" => {
            let st = client.get_sync_status()?;
            Ok(serde_json::to_value(st).map_err(|e| CoreError::Codec(e.to_string()))?)
        }
        "get_privacy_settings" => {
            let p = client.get_privacy_settings()?;
            Ok(json!({
                "screenshot_shield_enabled": p.screenshot_shield_enabled,
                "flag_secure_enabled": p.screenshot_shield_enabled,
                "hide_notification_preview": p.hide_notification_preview,
                "hide_notification_body": p.hide_notification_preview,
            }))
        }
        "update_privacy_settings" => {
            let cur = client.get_privacy_settings()?;
            let next = PrivacySettings {
                screenshot_shield_enabled: args
                    .get("screenshot_shield_enabled")
                    .or_else(|| args.get("flag_secure_enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(cur.screenshot_shield_enabled),
                hide_notification_preview: args
                    .get("hide_notification_preview")
                    .or_else(|| args.get("hide_notification_body"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(cur.hide_notification_preview),
            };
            let saved = client.update_privacy_settings(next)?;
            Ok(json!({
                "screenshot_shield_enabled": saved.screenshot_shield_enabled,
                "flag_secure_enabled": saved.screenshot_shield_enabled,
                "hide_notification_preview": saved.hide_notification_preview,
                "hide_notification_body": saved.hide_notification_preview,
            }))
        }

        unknown => Err(CoreError::InvalidState(format!(
            "未知的 FFI 命令: {unknown}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn call_dispatch(handle: *mut WeiYiClientHandle, cmd: Value) -> Value {
        let cstr = CString::new(cmd.to_string()).unwrap();
        let resp_ptr = weiyi_core_dispatch_json(handle, cstr.as_ptr());
        assert!(!resp_ptr.is_null());
        let resp_str = unsafe { CStr::from_ptr(resp_ptr) }
            .to_str()
            .unwrap()
            .to_string();
        weiyi_core_free_string(resp_ptr);
        serde_json::from_str(&resp_str).unwrap()
    }

    #[test]
    fn ffi_lifecycle_no_private_key_exposure_and_rejects_unavailable_keystore() {
        let ver = unsafe { CStr::from_ptr(weiyi_ffi_version()) }
            .to_str()
            .unwrap();
        assert_eq!(ver, "0.1.0");

        let dir = tempdir().unwrap();
        let db_path = dir.path().join("ffi_test.db");
        let key_hex = SqlCipherKey::generate().to_hex();

        // 1. 无安全锁屏（unavailable）必须拒绝初始化，绝不静默降级！
        let bad_cfg = CString::new(
            json!({
                "db_path": db_path.to_string_lossy(),
                "db_key_hex": key_hex,
                "keystore_security_level": "unavailable",
                "allow_insecure_localhost": true,
            })
            .to_string(),
        )
        .unwrap();
        let mut err_ptr: *mut c_char = ptr::null_mut();
        let bad_handle = weiyi_core_init(bad_cfg.as_ptr(), &mut err_ptr);
        assert!(
            bad_handle.is_null(),
            "unavailable keystore 必须拒绝对话初始化"
        );
        assert!(!err_ptr.is_null());
        let err_json = unsafe { CStr::from_ptr(err_ptr) }
            .to_str()
            .unwrap()
            .to_string();
        weiyi_core_free_string(err_ptr);
        assert!(err_json.contains("keystore_unavailable"));

        // 2. 合法密钥初始化 -> 创建身份 -> 严禁返回私钥字段
        let ok_cfg = CString::new(
            json!({
                "db_path": db_path.to_string_lossy(),
                "db_key_hex": key_hex,
                "keystore_security_level": "strong_box",
                "allow_insecure_localhost": true,
            })
            .to_string(),
        )
        .unwrap();
        let mut err_ptr2: *mut c_char = ptr::null_mut();
        let handle = weiyi_core_init(ok_cfg.as_ptr(), &mut err_ptr2);
        assert!(!handle.is_null(), "合法 SQLCipher 密钥应初始化成功");
        assert!(err_ptr2.is_null());

        let created = call_dispatch(
            handle,
            json!({"cmd": "create_identity", "args": {"display_name": "测试小明"}}),
        );
        assert_eq!(created["ok"], true);
        let dumped = created.to_string();
        assert!(
            !dumped.contains("ed25519_secret"),
            "FFI 返回严禁包含私钥字段"
        );
        assert!(!dumped.contains("db_key"), "FFI 返回严禁回传数据库密钥");
        assert_eq!(created["data"]["identity"]["nickname"], "测试小明");
        assert!(
            !created["data"]["identity"]["safety_fingerprint"]
                .as_str()
                .unwrap()
                .is_empty()
        );

        // 3. 外部 HTTP URL 邀请必须被拒
        let url_preview = call_dispatch(
            handle,
            json!({"cmd": "preview_contact_invite", "args": {"invite_code": "https://evil.example/invite"}}),
        );
        assert_eq!(url_preview["ok"], true);
        assert_eq!(url_preview["data"]["status"], "external_url_blocked");

        // 4. 仅有地址不得创建占位凭据；必须由节点签发真实授权后再导入。
        let cn_relay = call_dispatch(
            handle,
            json!({
                "cmd": "upsert_relay",
                "args": {
                    "base_url": "https://home.selfhost.example",
                    "display_name": "家庭自托管节点",
                    "enabled": true,
                    "is_default_recommended": false
                }
            }),
        );
        assert_eq!(cn_relay["ok"], false, "不得生成 pending 驿站凭据: {cn_relay}");
        assert_eq!(cn_relay["error"]["code"], "invalid_state");
        assert_eq!(call_dispatch(handle, json!({"cmd":"list_relays"}))["data"]["relays"], json!([]));

        // 写入真实令牌后再模拟 UI 仅传 enabled=false，确认绝不覆盖真实令牌
        let relay = weiyi_relay::config::RelayConfig::for_test("relay-self-real-1", dir.path().into());
        let bundle = weiyi_relay::provision::issue(
            &relay, "https://n1.selfhost.example",
            created["data"]["identity"]["device_id"].as_str().unwrap(), None, None,
        ).unwrap();
        let real_relay = call_dispatch(handle, json!({"cmd":"upsert_relay", "args":{"bundle": &bundle}}));
        assert_eq!(real_relay["ok"], true);
        let toggled = call_dispatch(
            handle,
            json!({
                "cmd": "set_relay_enabled",
                "args": {
                    "relay_id": "relay-self-real-1",
                    "enabled": false
                }
            }),
        );
        assert_eq!(toggled["ok"], true);
        assert_eq!(toggled["data"]["relay"]["enabled"], false);
        // 直接核验句柄底层数据库中的真实令牌未被覆盖
        {
            let guard = unsafe { &*handle }.client.lock().unwrap();
            let saved = guard
                .get_local_relay_config("relay-self-real-1")
                .unwrap()
                .unwrap();
            assert!(saved.read_token == bundle.read_token && saved.ack_token == bundle.ack_token);
            assert!(saved.contact_write_token == bundle.contact_write_token);
            assert!(saved.group_write_token.as_ref() == Some(&bundle.group_write_token));
            assert!(saved.group_receipt_write_token.as_ref() == Some(&bundle.group_receipt_write_token));
            assert!(!saved.enabled);
        }

        // 5. 验证创建空成员自建群后，传 conversation_id(conv_grp_*) 调 get_group_detail 也能纵深解析成功（修复 #29-3）
        let created_grp = call_dispatch(
            handle,
            json!({
                "cmd": "create_group",
                "args": { "name": "纵深测试群", "member_contact_ids": [] }
            }),
        );
        assert_eq!(created_grp["ok"], true);
        let conv_id = created_grp["data"]["conversation"]["conversation_id"]
            .as_str()
            .unwrap()
            .to_string();
        let detail_by_conv = call_dispatch(
            handle,
            json!({
                "cmd": "get_group_detail",
                "args": { "group_id": conv_id }
            }),
        );
        assert_eq!(
            detail_by_conv["ok"], true,
            "传入 conversation_id 查询群详情应通过纵深反查成功: {detail_by_conv}"
        );
        assert_eq!(detail_by_conv["data"]["group"]["active_member_count"], 1);
        assert_eq!(
            detail_by_conv["data"]["group"]["members"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // 6. 拉取事件不崩溃
        let ev_ptr = weiyi_core_poll_events_json(handle, 16);
        assert!(!ev_ptr.is_null());
        let ev_str = unsafe { CStr::from_ptr(ev_ptr) }
            .to_str()
            .unwrap()
            .to_string();
        weiyi_core_free_string(ev_ptr);
        let ev_json: Value = serde_json::from_str(&ev_str).unwrap();
        assert_eq!(ev_json["ok"], true);

        // 7. 安全关闭句柄并释放 Windows 文件锁
        weiyi_core_shutdown(handle);
        weiyi_core_free_string(ptr::null_mut());
        weiyi_core_shutdown(ptr::null_mut());
    }
}
