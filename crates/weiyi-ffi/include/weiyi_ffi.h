#ifndef WEIYI_FFI_H
#define WEIYI_FFI_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * OpenChat Rust 核心客户端不透明句柄。
 * 所有身份私钥、OpenMLS 状态与 SQLCipher 连接均封闭在 Rust 核心内，
 * UI 层严禁直接接触或持久化明文私钥。
 */
typedef struct WeiYiClientHandle WeiYiClientHandle;

/**
 * 返回 FFI 接口协议版本字符串（静态只读内存，调用方不得释放）。
 */
const char* weiyi_ffi_version(void);

/**
 * 仅供非 Android 宿主测试打开独立数据库。Android 调用此入口始终失败；
 * Android KeystoreBridge 必须在原生层经 JNI 开库，Flutter 只接收不透明句柄。
 *
 * 参数 config_json（UTF-8 JSON）示例：
 * {
 *   "db_path": "/data/user/0/.../weiyi.db",
 *   "db_key_hex": "<64位小写hex，仅供非 Android 测试>",
 *   "keystore_security_level": "strong_box" | "tee" | "software" | "test_memory",
 *   "allow_insecure_localhost": false
 * }
 *
 * 返回值：
 * - 成功：非空 WeiYiClientHandle*（结束后需调用 weiyi_core_shutdown 释放）。
 * - 失败：NULL；若 error_out 非空，则写入 UTF-8 JSON 错误字符串
 *   ({"code":"...","message":"..."})，调用方需通过 weiyi_core_free_string 释放。
 */
WeiYiClientHandle* weiyi_core_init(const char* config_json, char** error_out);

/**
 * 统一同步命令与查询分发接口。
 *
 * 参数 command_json（UTF-8 JSON）：
 *   {"cmd": "<command_name>", "args": { ... }}
 *
 * 返回值（UTF-8 JSON 字符串，调用方必须调用 weiyi_core_free_string 释放）：
 * - 成功：{"ok": true, "data": ...}
 * - 失败：{"ok": false, "error": {"code": "...", "message": "..."}}
 *
 * 支持命令清单（严禁朋友圈或未授权扩展）：
 * - 身份与设备：get_identity, create_identity, update_display_name
 * - 驿站配置与健康：list_relays, upsert_relay, set_relay_enabled, remove_relay, check_relay_health, publish_relay_route_update
 * - 首次加友与联系人：create_contact_invite, preview_contact_invite, send_contact_request,
 *   list_pending_invites, accept_contact_request, reject_contact_request,
 *   list_contacts, verify_contact_fingerprint, block_contact, unblock_contact, delete_contact
 * - 会话/消息/草稿/搜索：list_conversations, get_messages, get_message_delivery_detail,
 *   send_text_message, cancel_pending_message, resend_expired_message, delete_local_message,
 *   mark_conversation_read, save_draft, get_draft, search_local_messages
 * - 群聊与20人上限管理：create_group, get_group_detail, invite_to_group, cancel_group_invite,
 *   accept_group_invite, reject_group_invite, remove_group_member, request_leave_group
 * - 同步与隐私设置：sync_now, set_offline_mode, get_sync_status,
 *   get_privacy_settings, update_privacy_settings
 */
char* weiyi_core_dispatch_json(WeiYiClientHandle* handle, const char* command_json);

/**
 * 非阻塞拉取最多 max_events 条领域事件（如新消息到达、投递状态变更、群成员变更、指纹告警）。
 * 注意：事件载荷严禁包含私钥或通知明文正文。
 *
 * 返回值（UTF-8 JSON 字符串，调用方必须调用 weiyi_core_free_string 释放）：
 *   {"ok": true, "events": [ ... ]}
 */
char* weiyi_core_poll_events_json(WeiYiClientHandle* handle, uint32_t max_events);

/**
 * 释放由 weiyi_core_* 返回的 UTF-8 C 字符串内存。允许传入 NULL（安全空操作）。
 */
void weiyi_core_free_string(char* ptr);

/**
 * 执行 SQLCipher WAL checkpoint、安全清零内存密钥并销毁句柄。允许传入 NULL。
 */
void weiyi_core_shutdown(WeiYiClientHandle* handle);

#ifdef __cplusplus
}
#endif

#endif /* WEIYI_FFI_H */
