use super::*;

use serde_json::{json, Map, Value};

/// Chat-facing pages for the small Rust mobile shell.
///
/// This module deliberately does not keep a second copy of conversations or
/// members. Every render reads the encrypted core through `Backend::call`, so
/// the shell cannot display a stale/mock conversation after a mutation.

fn str_field(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
    })
}

fn timestamp_ms(value: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| {
        let raw = value.get(*key)?;
        raw.as_u64()
            .or_else(|| raw.as_i64().and_then(|n| u64::try_from(n).ok()))
            .or_else(|| raw.as_str().and_then(|s| s.parse::<u64>().ok()))
    })
}

fn bool_field(value: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_bool))
        .unwrap_or(false)
}

fn usize_field(value: &Value, keys: &[&str]) -> Option<usize> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
    })
}

fn text(text: impl Into<String>) -> Value {
    json!({"type":"text", "text": text.into()})
}

fn button(text_value: impl Into<String>, action: impl Into<String>, params: Value) -> Value {
    json!({
        "type": "button",
        "text": text_value.into(),
        "action": action.into(),
        "params": params,
    })
}

fn input(key: &str, label: &str, value: impl Into<String>) -> Value {
    json!({"type":"input", "key":key, "label":label, "value":value.into()})
}

fn composer_input(key: &str, label: &str, value: impl Into<String>) -> Value {
    json!({
        "type":"input",
        "key":key,
        "label":label,
        "value":value.into(),
        "multiline":true,
        "min_lines":3,
        "max_lines":5,
    })
}

fn check(key: &str, label: impl Into<String>, checked: bool) -> Value {
    json!({"type":"check", "key":key, "text":label.into(), "checked":checked})
}

fn page(title: &str, items: Vec<Value>) -> Value {
    json!({"title": title, "items": items})
}

fn call(db: &mut dyn Backend, cmd: &str, args: Value) -> Result<Value, String> {
    let mut args = args;
    if matches!(
        cmd,
        "list_conversations" | "get_messages" | "get_conversation"
    ) {
        args["compact"] = json!(true);
    }
    db.call(cmd, args)
}

fn array<'a>(value: &'a Value, keys: &[&str]) -> &'a [Value] {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_array))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn conversation_id(s: &State) -> &str {
    s.id.as_str()
}

fn render_messages(s: &State, db: &mut dyn Backend) -> Result<Value, String> {
    let mut items = vec![
        input("search", "仅搜索本地加密消息", s.draft.clone()),
        button("搜索", "chat.search", json!({})),
        button("同步", "chat.refresh", json!({})),
        button("发起群聊", "open", json!({"route":"new_group", "id":""})),
    ];
    if !s.draft.trim().is_empty() {
        let results = call(
            db,
            "search_local_messages",
            json!({"query": s.draft.trim(), "limit": 100}),
        )?;
        let hits = array(&results, &["hits", "items"]);
        items.push(text(format!("本地搜索结果 · {} 条", hits.len())));
        if hits.is_empty() {
            items.push(text("没有匹配的本地消息。"));
        } else {
            for hit in hits {
                let id = str_field(hit, &["conversation_id"]).unwrap_or_default();
                if id.is_empty() {
                    continue;
                }
                let title = str_field(hit, &["conversation_title", "title"])
                    .unwrap_or_else(|| "未命名会话".to_string());
                let sender = str_field(hit, &["sender_name", "sender_display_name"])
                    .unwrap_or_else(|| "未知成员".to_string());
                let snippet = str_field(hit, &["snippet", "body"])
                    .unwrap_or_else(|| "（无正文）".to_string());
                let mut params = json!({"route":"chat", "id": id});
                if let Some(timestamp) = timestamp_ms(hit, &["created_at_ms"]) {
                    params["timestamp_ms"] = json!(timestamp);
                }
                items.push(button(
                    format!("{title}\n{sender}\n{snippet}"),
                    "open",
                    params,
                ));
            }
        }
        return Ok(page("消息", items));
    }
    let data = call(
        db,
        "list_conversations",
        json!({"limit": 50, "offset": s.page}),
    )?;
    let conversations = array(&data, &["conversations", "items"]);
    if conversations.is_empty() {
        items.push(text("还没有会话。请从已验证联系人开始单聊，或发起群聊。"));
    } else {
        for conversation in conversations {
            let id = str_field(conversation, &["conversation_id", "id"]).unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let title = str_field(conversation, &["title", "name"])
                .unwrap_or_else(|| "未命名会话".to_string());
            let kind = str_field(conversation, &["kind", "type", "conversation_type"])
                .unwrap_or_else(|| "direct".to_string());
            let preview = str_field(
                conversation,
                &["last_message_preview", "draft_preview", "draft_text"],
            )
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "暂无消息".to_string());
            let unread = usize_field(conversation, &["unread_count"]).unwrap_or(0);
            let member_count = usize_field(conversation, &["active_member_count", "member_count"]);
            let suffix = if kind == "group" {
                member_count
                    .map(|n| format!("群聊 · {n} 人"))
                    .unwrap_or_else(|| "群聊".to_string())
            } else {
                "单聊".to_string()
            };
            let unread_suffix = if unread > 0 {
                format!(" · 未读 {unread}")
            } else {
                String::new()
            };
            items.push(button(
                format!("{title}\n{suffix}{unread_suffix}\n{preview}"),
                "open",
                json!({"route":"chat", "id": id}),
            ));
        }
        if s.page > 0 {
            items.push(button(
                "较新的会话",
                "chat.previous_conversations",
                json!({}),
            ));
        }
        if conversations.len() == 50 {
            items.push(button(
                "更早的会话",
                "chat.more_conversations",
                json!({"offset": s.page.saturating_add(50)}),
            ));
        }
    }
    Ok(page("消息", items))
}

fn render_message_detail(s: &State, db: &mut dyn Backend) -> Result<Value, String> {
    let message = call(db, "get_message", json!({"message_id": s.id}))
        .ok()
        .and_then(|v| v.get("message").cloned());
    let detail = call(
        db,
        "get_message_delivery_detail",
        json!({"message_id": s.id}),
    )?;
    let message_id = str_field(&detail, &["message_id"]).unwrap_or_else(|| s.id.clone());
    let conversation_id = str_field(&detail, &["conversation_id"]).unwrap_or_default();
    let state = str_field(&detail, &["delivery_state"]).unwrap_or_else(|| "unknown".to_string());
    let label = str_field(&detail, &["delivery_label"]).unwrap_or_else(|| state.clone());
    let mut items = vec![text(format!("消息投递详情\n状态：{label}"))];
    if let Some(timestamp) = timestamp_ms(&detail, &["expires_at_ms"]) {
        items.push(json!({
            "type": "text",
            "text": "固定 7 天寄存到期时间",
            "timestamp_ms": timestamp,
        }));
    } else {
        items.push(text("固定 7 天寄存边界未知"));
    }
    if let Some(message) = message {
        let body = str_field(&message, &["body"]).unwrap_or_else(|| "（无正文）".to_string());
        let sender = str_field(&message, &["sender_display_name", "sender_name"])
            .unwrap_or_else(|| "未知成员".to_string());
        items.push(text(format!("{sender}\n{body}")));
        items.push(json!({"type":"copy","key":"copy_message","text":"复制消息正文","value":body}));
    }
    if bool_field(&detail, &["degraded_single_relay"]) {
        items.push(text("当前为单驿站降级状态，未改变消息的固定到期时间。"));
    }
    for replica in array(&detail, &["relay_replicas"]) {
        let relay = str_field(replica, &["relay_id", "relay_base_url"])
            .unwrap_or_else(|| "未知驿站".to_string());
        let replica_state =
            str_field(replica, &["status"]).unwrap_or_else(|| "unknown".to_string());
        items.push(text(format!("驿站副本：{relay} · {replica_state}")));
    }
    for recipient in array(&detail, &["recipients"]) {
        let name =
            str_field(recipient, &["display_name"]).unwrap_or_else(|| "未知成员".to_string());
        let recipient_state = str_field(recipient, &["state_label", "state"])
            .unwrap_or_else(|| "unknown".to_string());
        items.push(text(format!("收件设备：{name} · {recipient_state}")));
    }
    if state == "pending" {
        items.push(button(
            "取消待发消息",
            "chat.cancel_pending",
            json!({"message_id": message_id}),
        ));
    }
    if state == "expired_unconfirmed" || state == "retryable_failure" {
        items.push(button(
            "作为新消息重发",
            "chat.resend",
            json!({"message_id": message_id}),
        ));
    }
    items.push(button(
        "仅从本机删除",
        "chat.delete_local",
        json!({"message_id": message_id}),
    ));
    if !conversation_id.is_empty() {
        items.push(button(
            "返回聊天",
            "open",
            json!({"route": "chat", "id": conversation_id}),
        ));
    } else {
        items.push(button(
            "返回消息",
            "open",
            json!({"route": "messages", "id": ""}),
        ));
    }
    Ok(page("消息详情", items))
}

fn render_chat(s: &State, db: &mut dyn Backend) -> Result<Value, String> {
    if conversation_id(s).is_empty() {
        return Ok(page(
            "聊天",
            vec![
                text("缺少会话标识，无法打开聊天。"),
                button("返回消息", "open", json!({"route":"messages", "id":""})),
            ],
        ));
    }
    let conversation_data = call(
        db,
        "get_conversation",
        json!({"conversation_id": conversation_id(s)}),
    )?;
    let conversation = conversation_data
        .get("conversation")
        .filter(|value| !value.is_null());
    if conversation.is_none() {
        return Ok(page(
            "聊天",
            vec![
                text("本机没有这个会话。"),
                button("返回消息", "open", json!({"route":"messages", "id":""})),
            ],
        ));
    }
    // Entering a visible chat clears only this device's unread counter. The
    // core operation is local and intentionally does not create a read receipt.
    if conversation
        .and_then(|value| usize_field(value, &["unread_count"]))
        .unwrap_or(0)
        > 0
    {
        call(
            db,
            "mark_conversation_read",
            json!({"conversation_id": conversation_id(s)}),
        )?;
    }
    let title = conversation
        .and_then(|v| str_field(v, &["title", "name"]))
        .unwrap_or_else(|| "聊天".to_string());
    let kind = conversation
        .and_then(|v| str_field(v, &["kind", "type", "conversation_type"]))
        .unwrap_or_else(|| "direct".to_string());
    let group_id = conversation
        .and_then(|v| str_field(v, &["group_id"]))
        .unwrap_or_else(|| conversation_id(s).to_string());
    let group_membership = conversation
        .and_then(|v| str_field(v, &["group_membership_state", "local_member_state"]))
        .unwrap_or_else(|| "active".to_string());
    let needs_reinvite = conversation
        .map(|v| bool_field(v, &["needs_reinvite"]))
        .unwrap_or(false);
    let mut can_send = kind != "group"
        || (group_membership == "active" && !needs_reinvite);
    let mut send_block_reason = if group_membership == "left" {
        Some("你已退出此群聊，不能发送新消息。")
    } else if group_membership == "removed" {
        Some("你已被移出此群聊，不能发送新消息。")
    } else if group_membership == "leave_pending" {
        Some("退出群聊申请处理中，暂不能发送新消息。")
    } else if needs_reinvite || group_membership == "epoch_gap_unrecoverable" {
        Some("本机群状态需要重新邀请后才能发送新消息。")
    } else {
        None
    };
    if kind == "group" {
        if let Ok(group_data) = call(db, "get_group_detail", json!({"group_id": group_id})) {
            if let Some(group) = group_data.get("group").filter(|v| !v.is_null()) {
                if group.get("can_send").and_then(Value::as_bool) == Some(false) {
                    can_send = false;
                    if send_block_reason.is_none() {
                        send_block_reason = Some("当前群成员状态不可发送新消息。");
                    }
                }
            }
        }
    }
    let draft = call(
        db,
        "get_draft",
        json!({"conversation_id": conversation_id(s)}),
    )
    .ok()
    .and_then(|v| str_field(&v, &["body", "draft_text"]))
    .unwrap_or_else(|| s.draft.clone());
    // Fetch each already-loaded window from the core again instead of keeping
    // plaintext messages in State. Older windows are emitted first so the
    // Android shell can prepend them without replacing the visible messages.
    let mut message_pages = Vec::new();
    let mut has_more = false;
    let mut oldest_seq = None;
    for cursor in s.message_cursors.iter().rev() {
        let page = call(
            db,
            "get_messages",
            json!({"conversation_id": conversation_id(s), "limit": 80, "before_seq": cursor}),
        )?;
        if oldest_seq.is_none() {
            oldest_seq = page.get("oldest_seq").and_then(Value::as_i64);
            has_more = page.get("has_more").and_then(Value::as_bool).unwrap_or(false);
        }
        message_pages.push(array(&page, &["messages", "items"]).to_vec());
    }
    let mut latest_args = json!({"conversation_id": conversation_id(s), "limit": 80});
    if let Some(upper) = s.message_upper_bound {
        latest_args["before_seq"] = json!(upper);
    }
    let latest = call(db, "get_messages", latest_args)?;
    if s.message_cursors.is_empty() {
        oldest_seq = latest.get("oldest_seq").and_then(Value::as_i64);
        has_more = latest.get("has_more").and_then(Value::as_bool).unwrap_or(false);
    }
    message_pages.push(array(&latest, &["messages", "items"]).to_vec());
    let messages = json!({"messages": message_pages.into_iter().flatten().collect::<Vec<_>>(),
        "oldest_seq": oldest_seq, "has_more": has_more});
    let mut items = vec![text(format!(
        "{title} · {}",
        if kind == "group" { "群聊" } else { "单聊" }
    ))];
    if kind == "group" {
        items.push(button(
            "查看群详情",
            "open",
            json!({"route":"group", "id": group_id}),
        ));
    }
    if has_more {
        if let Some(oldest) = oldest_seq {
            items.push(button(
                "更早消息",
                "chat.more_messages",
                json!({"before_seq": oldest, "visible_latest": array(&latest, &["messages", "items"])
                    .iter().filter_map(|m| m["seq"].as_i64()).max()}),
            ));
        }
    }
    let msgs = array(&messages, &["messages", "items"]);
    if msgs.is_empty() {
        items.push(text("暂无消息。消息正文仅在本机解密后显示。"));
    } else {
        for message in msgs {
            let body = str_field(message, &["body"]).unwrap_or_else(|| "（无正文）".to_string());
            let sender = str_field(message, &["sender_display_name", "sender_name"])
                .unwrap_or_else(|| "未知成员".to_string());
            let outgoing = bool_field(message, &["is_outgoing"]);
            let system = bool_field(message, &["is_system"]);
            let delivery = str_field(message, &["delivery_label", "delivery_state"]);
            let prefix = if system {
                "系统"
            } else if outgoing {
                "我"
            } else {
                sender.as_str()
            };
            let status = delivery
                .filter(|v| !v.is_empty())
                .map(|v| format!(" · {v}"))
                .unwrap_or_else(|| " · 已接收".to_string());
            let detail = if outgoing {
                status.trim_start_matches(" · ").to_string()
            } else {
                format!("{prefix}{status}")
            };
            let message_id = str_field(message, &["message_id", "id"]).unwrap_or_default();
            if !message_id.is_empty() && !system {
                let mut message_item = json!({
                    "type": "message",
                    "text": body.clone(),
                    "detail": detail,
                    "mine": outgoing,
                    "avatar_text": if outgoing { "我".to_string() } else {
                        sender.chars().next().map(|c| c.to_string()).unwrap_or_else(|| "成".to_string())
                    },
                    "copy_text": body.clone(),
                    "action": "chat.delivery",
                    "params": {"message_id": message_id},
                });
                if let Some(timestamp) = timestamp_ms(message, &["created_at_ms"]) {
                    message_item["timestamp_ms"] = json!(timestamp);
                }
                items.push(message_item);
            } else {
                items.push(text(format!("{prefix}{status}\n{body}")));
            }
        }
    }
    if s.page > 0 {
        items.push(button("回到最新消息", "chat.latest_messages", json!({})));
    }
    if can_send && bool_field(
        conversation.unwrap_or(&Value::Null),
        &[
            "membership_change_unconfirmed",
            "member_changed_since_draft",
        ],
    ) {
        items.push(text(
            "群成员在草稿期间发生变化。发送前请确认，系统会使用当前群组状态加密。",
        ));
        items.push(check(
            "confirm_member_change",
            "我确认按当前成员状态发送",
            false,
        ));
    }
    if !can_send {
        if let Some(reason) = send_block_reason {
            items.push(text(reason));
        }
    } else if !s.confirm.is_empty() {
        items.push(text(s.confirm.clone()));
        items.push(button(
            "确认发送",
            "chat.confirm_send",
            json!({"conversation_id": conversation_id(s)}),
        ));
    }
    if can_send {
        items.push(composer_input("draft", "消息", draft));
        items.push(button(
            "保存草稿",
            "chat.save_draft",
            json!({"conversation_id": conversation_id(s)}),
        ));
        items.push(button(
            "发送",
            "chat.send",
            json!({"conversation_id": conversation_id(s)}),
        ));
    }
    items.push(button(
        "标为已读",
        "chat.mark_read",
        json!({"conversation_id": conversation_id(s)}),
    ));
    Ok(page(&title, items))
}

fn render_new_group(db: &mut dyn Backend) -> Result<Value, String> {
    let data = call(db, "list_contacts", json!({}))?;
    let contacts = array(&data, &["contacts", "items"]);
    let mut items = vec![
        input("group_name", "群名称", ""),
        text("仅可邀请已验证且未拉黑的联系人。群上限 20 人，含群主及待处理邀请名额。"),
    ];
    let mut available = 0usize;
    for contact in contacts {
        let id = str_field(contact, &["identity_id", "contact_id"]).unwrap_or_default();
        if id.is_empty() || bool_field(contact, &["blocked"]) {
            continue;
        }
        let state = str_field(contact, &["verification_state", "trust_state"])
            .unwrap_or_else(|| "unknown".to_string());
        if state != "verified" {
            continue;
        }
        available += 1;
        let name = str_field(contact, &["display_name", "nickname"])
            .unwrap_or_else(|| "未命名联系人".to_string());
        items.push(check(
            &format!("invitee:{id}"),
            format!("{name} · 已验证"),
            false,
        ));
    }
    if available == 0 {
        items.push(text("暂无可邀请的已验证联系人。"));
    } else {
        items.push(button("创建群聊", "chat.create_group", json!({})));
    }
    Ok(page("发起群聊", items))
}

fn render_group(s: &State, db: &mut dyn Backend) -> Result<Value, String> {
    if s.id.is_empty() {
        return Ok(page(
            "群详情",
            vec![
                text("缺少群标识，无法读取群详情。"),
                button("返回消息", "open", json!({"route":"messages", "id":""})),
            ],
        ));
    }
    let data = call(db, "get_group_detail", json!({"group_id": s.id}))?;
    let group = data.get("group").unwrap_or(&data);
    let name = str_field(group, &["group_name", "name"]).unwrap_or_else(|| "群聊".to_string());
    let epoch = str_field(group, &["current_epoch", "epoch"]).unwrap_or_else(|| {
        group
            .get("current_epoch")
            .and_then(Value::as_u64)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "未知".to_string())
    });
    let active = usize_field(group, &["active_member_count"]).unwrap_or(0);
    let pending = usize_field(group, &["pending_invite_count"]).unwrap_or(0);
    let max = usize_field(group, &["max_members"]).unwrap_or(20);
    let owner = bool_field(group, &["is_local_owner", "is_self_owner"]);
    let can_send = bool_field(group, &["can_send"]);
    let membership = str_field(group, &["membership_state", "local_member_state"])
        .unwrap_or_else(|| "unknown".to_string());
    let mut items = vec![
        text(format!(
            "{name}\n成员 {active}/{max} · 待处理邀请 {pending} · MLS epoch {epoch}"
        )),
        text(format!("本机成员状态：{}", super::people::status_label(&membership))),
    ];
    if !can_send {
        items.push(text("当前状态不可发送新消息。"));
    }
    let invite_slots = max.saturating_sub(active.saturating_add(pending));
    if owner && membership == "active" && invite_slots > 0 {
        items.push(button("邀请成员", "chat.invite", json!({"group_id": s.id})));
        let contacts = call(db, "list_contacts", json!({}))?;
        for contact in array(&contacts, &["contacts", "items"]) {
            let id = str_field(contact, &["identity_id", "contact_id"]).unwrap_or_default();
            let state = str_field(contact, &["verification_state", "trust_state"])
                .unwrap_or_else(|| "unknown".to_string());
            if id.is_empty()
                || state != "verified"
                || bool_field(contact, &["blocked"])
                || array(group, &["members"]).iter().any(|member| {
                    str_field(member, &["identity_id", "account_id"]).as_deref()
                        == Some(id.as_str())
                })
            {
                continue;
            }
            let contact_name = str_field(contact, &["display_name", "nickname"])
                .unwrap_or_else(|| "未命名联系人".to_string());
            items.push(check(
                &format!("group_invitee:{id}"),
                format!("邀请：{contact_name}"),
                false,
            ));
        }
    } else if owner && membership == "active" {
        items.push(text(format!("群成员名额已满（{max} 人，含待处理邀请），暂不能继续邀请。")));
    } else if owner && membership != "active" {
        items.push(text("当前本机群成员状态不可管理邀请或成员。"));
    }
    for member in array(group, &["members"]) {
        let id = str_field(member, &["identity_id", "account_id"]).unwrap_or_default();
        let member_name = str_field(member, &["display_name", "nickname"])
            .unwrap_or_else(|| "未命名成员".to_string());
        let role = str_field(member, &["role"]).unwrap_or_else(|| "member".to_string());
        let state = str_field(member, &["state"]).unwrap_or_else(|| "active".to_string());
        items.push(text(format!("{member_name} · {} · {}", super::people::status_label(&role),
            super::people::status_label(&state))));
        if owner && membership == "active" && !bool_field(member, &["is_self"]) && !id.is_empty() {
            items.push(button(
                format!("移除 {member_name}"),
                "chat.remove_member",
                json!({"group_id": s.id, "target_identity_id": id}),
            ));
        }
    }
    for invite in array(group, &["pending_invites"]) {
        let id = str_field(invite, &["invite_id"]).unwrap_or_default();
        let name = str_field(invite, &["peer_display_name", "target_nickname"])
            .unwrap_or_else(|| "待确认联系人".to_string());
        items.push(text(format!("待处理邀请：{name}")));
        if owner && membership == "active" && !id.is_empty() {
            items.push(button(
                "取消邀请",
                "chat.cancel_group_invite",
                json!({"group_id": s.id, "invite_id": id}),
            ));
        }
    }
    if bool_field(group, &["can_leave"]) {
        items.push(button(
            "申请退出群聊",
            "chat.leave_group",
            json!({"group_id": s.id}),
        ));
    } else if membership == "active" {
        items.push(text("群主仍有其他成员时不能退出；首版不支持群主转让。"));
    }
    items.push(button("刷新群详情", "refresh", json!({})));
    Ok(page(&name, items))
}

pub(super) fn render(s: &State, db: &mut dyn Backend) -> Result<Value, String> {
    match s.route.as_str() {
        "messages" => render_messages(s, db),
        "chat" => render_chat(s, db),
        "message_detail" => render_message_detail(s, db),
        "new_group" => render_new_group(db),
        "group" => render_group(s, db),
        _ => Ok(page(
            "消息",
            vec![
                text("暂不支持的消息页面。"),
                button("返回消息", "open", json!({"route":"messages", "id":""})),
            ],
        )),
    }
}

/// Merge shell-collected inputs with action parameters. Parameters win over
/// inputs, which lets a button bind an immutable id while the form supplies
/// the editable body/name/member selections.
fn merged(value: &Value) -> Value {
    let mut out = Map::new();
    if let Some(obj) = value.as_object() {
        for (key, val) in obj {
            if key != "params" && key != "inputs" && key != "values" {
                out.insert(key.clone(), val.clone());
            }
        }
        for key in ["inputs", "values"] {
            if let Some(extra) = obj.get(key).and_then(Value::as_object) {
                for (k, v) in extra {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(params) = obj.get("params").and_then(Value::as_object) {
            for (k, v) in params {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

fn required_string(args: &Value, keys: &[&str]) -> Result<String, String> {
    str_field(args, keys)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("缺少必填字段：{}", keys.join(" / ")))
}

fn id_or(args: &Value, keys: &[&str], fallback: &str) -> String {
    str_field(args, keys)
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

fn selected_ids(args: &Value) -> Vec<String> {
    if let Some(arr) = args.get("invitee_identity_ids").and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
    }
    if let Some(arr) = args.get("member_contact_ids").and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
    }
    args.as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(key, value)| {
                    key.strip_prefix("invitee:")
                        .or_else(|| key.strip_prefix("group_invitee:"))
                        .filter(|_| value.as_bool() == Some(true))
                        .map(ToOwned::to_owned)
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn act(
    s: &mut State,
    db: &mut dyn Backend,
    action: &str,
    value: &Value,
) -> Result<(), String> {
    let args = merged(value);
    match action {
        "refresh" | "chat.refresh" => {
            call(db, "sync_now", json!({}))?;
            s.notice = "已请求同步；页面将从本地核心重新读取。".to_string();
        }
        "chat.mark_read" => {
            let id = id_or(&args, &["conversation_id"], conversation_id(s));
            call(db, "mark_conversation_read", json!({"conversation_id": id}))?;
            s.notice = "已标为已读。".to_string();
        }
        "chat.search" => {
            let query = required_string(&args, &["search", "query"])?;
            let result = call(
                db,
                "search_local_messages",
                json!({"query": query, "limit": 100}),
            )?;
            let count = array(&result, &["hits", "items"]).len();
            s.draft = query;
            s.notice = format!("本地搜索完成：找到 {count} 条消息。请从消息列表进入对应会话查看。");
        }
        "chat.more_messages" => {
            let before = args
                .get("before_seq")
                .and_then(Value::as_u64)
                .ok_or_else(|| "缺少历史分页游标 before_seq".to_string())?;
            let before = i64::try_from(before).map_err(|_| "历史分页游标无效".to_string())?;
            if s.message_upper_bound.is_none() {
                // Freeze what the user saw, not a newer head received between render and tap.
                s.message_upper_bound = Some(args["visible_latest"].as_i64()
                    .filter(|seq| *seq >= before)
                    .and_then(|seq| seq.checked_add(1))
                    .ok_or("历史页已更新，请重新翻页")?);
            }
            if s.message_cursors.last().copied() != Some(before) {
                s.message_cursors.push(before);
            }
            s.page = usize::try_from(before).map_err(|_| "历史分页游标无效".to_string())?;
        }
        "chat.more_conversations" => {
            let offset = args
                .get("offset")
                .and_then(Value::as_u64)
                .ok_or_else(|| "缺少会话分页游标 offset".to_string())?;
            s.page = usize::try_from(offset).map_err(|_| "会话分页游标无效".to_string())?;
        }
        "chat.previous_conversations" => {
            s.page = s.page.saturating_sub(50);
        }
        "chat.latest_messages" => {
            s.page = 0;
            s.message_cursors.clear();
            s.message_upper_bound = None;
        }
        "chat.save_draft" => {
            let id = id_or(&args, &["conversation_id"], conversation_id(s));
            let body = str_field(&args, &["draft", "body", "draft_text"]).unwrap_or_default();
            call(
                db,
                "save_draft",
                json!({"conversation_id": id, "body": body}),
            )?;
            s.draft = body;
            s.notice = "草稿已保存。".to_string();
        }
        "chat.send" | "chat.confirm_send" => {
            let id = id_or(&args, &["conversation_id"], conversation_id(s));
            let body = required_string(&args, &["draft", "body", "text"])?;
            let confirm = action == "chat.confirm_send"
                || bool_field(
                    &args,
                    &["confirm_member_change", "confirm_membership_change"],
                );
            let result = match call(
                db,
                "send_text_message",
                json!({
                    "conversation_id": id,
                    "body": body,
                    "confirm_membership_change": confirm,
                }),
            ) {
                Ok(result) => result,
                Err(error)
                    if error.contains("群成员已变化，请确认发送")
                        || error.contains("group_membership_changed") =>
                {
                    // Core returns GroupMembershipChanged as an error. Keep
                    // the draft and require a second, explicit button tap.
                    s.draft = body;
                    s.confirm = "群成员已变化，请确认发送。".to_string();
                    s.notice = "发送已暂停，需明确确认当前成员状态。".to_string();
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            if result
                .get("requires_member_change_confirmation")
                .and_then(Value::as_bool)
                == Some(true)
            {
                s.confirm = "群成员已变化，请再次确认发送。".to_string();
                return Ok(());
            }
            // The core persists messages and drafts separately. Clear the
            // draft only after the message transaction succeeds.
            call(db, "save_draft", json!({"conversation_id": id, "body": ""}))?;
            s.draft.clear();
            s.confirm.clear();
            s.notice = "消息已提交到本地发送队列。".to_string();
        }
        "chat.cancel_pending" => {
            let id = required_string(&args, &["message_id"])?;
            call(db, "cancel_pending_message", json!({"message_id": id}))?;
            s.notice = "待发消息已取消。".to_string();
        }
        "chat.resend" => {
            let id = required_string(&args, &["message_id", "original_message_id"])?;
            call(db, "resend_expired_message", json!({"message_id": id}))?;
            s.notice = "已作为新消息重新加入发送队列。".to_string();
        }
        "chat.delete_local" => {
            let id = required_string(&args, &["message_id"])?;
            call(db, "delete_local_message", json!({"message_id": id}))?;
            s.notice = "消息已从本机删除；对方设备上的记录不受影响。".to_string();
        }
        "chat.create_group" => {
            let name = required_string(&args, &["group_name", "name"])?;
            let ids = selected_ids(&args);
            if ids.is_empty() {
                return Err("请至少选择一位已验证联系人".to_string());
            }
            if ids.len() + 1 > 20 {
                return Err("群聊最多 20 人（含群主），请减少邀请人数".to_string());
            }
            let result = call(
                db,
                "create_group",
                json!({
                    "group_name": name,
                    "invitee_identity_ids": ids,
                }),
            )?;
            let id = result
                .get("conversation")
                .and_then(|v| str_field(v, &["conversation_id"]))
                .or_else(|| {
                    result
                        .get("group")
                        .and_then(|v| str_field(v, &["conversation_id"]))
                })
                .ok_or_else(|| {
                    "建群结果缺少 conversation_id，拒绝把 group_id 当作聊天路由".to_string()
                })?;
            s.notice = "群聊已创建，邀请已提交。".to_string();
            s.go("chat", &id);
        }
        "chat.invite" => {
            let group_id = id_or(&args, &["group_id"], &s.id);
            let ids = selected_ids(&args);
            let id = required_string(&args, &["invitee_identity_id", "contact_id"]);
            let selected_count = if id.is_ok() { 1 } else { ids.len() };
            if selected_count == 0 {
                return Err("请选择要邀请的已验证联系人".to_string());
            }
            if let Ok(group_data) = call(db, "get_group_detail", json!({"group_id": group_id})) {
                let group = group_data.get("group").unwrap_or(&group_data);
                let membership = str_field(group, &["membership_state", "local_member_state"])
                    .unwrap_or_else(|| "active".to_string());
                if membership != "active" {
                    return Err("当前本机群成员状态不可邀请成员".to_string());
                }
                let active = usize_field(group, &["active_member_count"]).unwrap_or(0);
                let pending = usize_field(group, &["pending_invite_count"]).unwrap_or(0);
                let max = usize_field(group, &["max_members"]).unwrap_or(20);
                if active.saturating_add(pending).saturating_add(selected_count) > max {
                    return Err(format!("群成员名额不足（上限 {max} 人，含待处理邀请）"));
                }
            }
            if let Ok(single) = id {
                call(
                    db,
                    "invite_to_group",
                    json!({"group_id": group_id, "invitee_identity_id": single}),
                )?;
            } else if !ids.is_empty() {
                call(
                    db,
                    "invite_to_group",
                    json!({"group_id": group_id, "contact_ids": ids}),
                )?;
            } else {
                return Err("请选择要邀请的已验证联系人".to_string());
            }
            s.notice = "群邀请已提交。".to_string();
        }
        "chat.cancel_group_invite" => {
            let group_id = id_or(&args, &["group_id"], &s.id);
            let invite_id = required_string(&args, &["invite_id"])?;
            call(
                db,
                "cancel_group_invite",
                json!({"group_id": group_id, "invite_id": invite_id}),
            )?;
            s.notice = "群邀请已取消。".to_string();
        }
        "chat.remove_member" => {
            let group_id = id_or(&args, &["group_id"], &s.id);
            let target = required_string(&args, &["target_identity_id", "target_account_id"])?;
            call(
                db,
                "remove_group_member",
                json!({"group_id": group_id, "target_identity_id": target}),
            )?;
            s.notice = "成员移除请求已提交。对方设备上的历史记录不会被删除。".to_string();
        }
        "chat.leave_group" => {
            let group_id = id_or(&args, &["group_id"], &s.id);
            call(db, "request_leave_group", json!({"group_id": group_id}))?;
            s.notice = "已申请退出群聊；成员变更待群主提交后生效。".to_string();
        }
        "chat.delivery" => {
            let id = required_string(&args, &["message_id"])?;
            s.go("message_detail", &id);
        }
        _ => return Err(format!("未知消息操作：{action}")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        calls: Vec<String>,
        send_error: bool,
        delivery_state: String,
        group_state: Option<String>,
        group_can_send: Option<bool>,
        message_before: Vec<Option<i64>>,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                calls: Vec::new(),
                send_error: false,
                delivery_state: "pending".to_string(),
                group_state: None,
                group_can_send: None,
                message_before: Vec::new(),
            }
        }
    }

    impl Backend for FakeBackend {
        fn call(&mut self, cmd: &str, args: Value) -> Result<Value, String> {
            self.calls.push(cmd.to_string());
            match cmd {
                "list_conversations" => Ok(json!({
                    "conversations": [{
                        "conversation_id": "conv_1",
                        "kind": "direct",
                        "title": "Bob",
                    }]
                })),
                "get_conversation" => Ok(json!({
                    "conversation": if args["conversation_id"] == "msg_1" {
                        Value::Null
                    } else if args["conversation_id"] == "conv_group" {
                        json!({
                            "conversation_id": "conv_group",
                            "kind": "group",
                            "title": "测试群",
                            "group_id": "grp_1",
                            "group_membership_state": self.group_state.as_deref().unwrap_or("active"),
                            "needs_reinvite": false,
                            "unread_count": 0,
                        })
                    } else {
                        json!({
                            "conversation_id": "conv_1",
                            "kind": "direct",
                            "title": "Bob",
                            "unread_count": 2,
                        })
                    }
                })),
                "get_draft" => Ok(json!({"body": ""})),
                "get_messages" => {
                    self.message_before.push(args["before_seq"].as_i64());
                    Ok(json!({
                    "conversation_id": "conv_1",
                    "messages": [{
                        "seq": 40,
                        "message_id": "msg_1",
                        "body": "真实正文",
                        "sender_display_name": "Bob",
                        "is_outgoing": false,
                        "is_system": false,
                        "delivery_label": "已送达",
                        "created_at_ms": 123,
                    }, {
                        "seq": 41,
                        "message_id": "msg_system",
                        "body": "成员已加入群聊",
                        "sender_display_name": "系统",
                        "is_outgoing": false,
                        "is_system": true,
                        "created_at_ms": 124,
                    }],
                    "oldest_seq": if args["before_seq"].is_null() { 40 } else { 20 },
                    "has_more": self.message_before.len() == 1,
                }))
                }
                "get_group_detail" => Ok(json!({
                    "group": {
                        "group_id": "grp_1",
                        "group_name": "测试群",
                        "membership_state": self.group_state.as_deref().unwrap_or("active"),
                        "can_send": self.group_can_send.unwrap_or(true),
                        "is_local_owner": true,
                        "can_leave": false,
                        "active_member_count": 2,
                        "pending_invite_count": 0,
                        "max_members": 20,
                        "members": [],
                        "pending_invites": [],
                    }
                })),
                "search_local_messages" => Ok(json!({
                    "hits": [{
                        "conversation_id": "conv_1",
                        "conversation_title": "Bob",
                        "sender_name": "Bob",
                        "snippet": "needle 正文",
                        "created_at_ms": 123,
                    }]
                })),
                "get_message_delivery_detail" => Ok(json!({
                    "message_id": "msg_1",
                    "conversation_id": "conv_1",
                    "delivery_state": self.delivery_state,
                    "delivery_label": "状态",
                    "expires_at_ms": 456,
                    "relay_replicas": [],
                    "recipients": [],
                })),
                "get_message" => Ok(json!({
                    "message": {
                        "message_id": "msg_1",
                        "body": "真实正文",
                        "sender_display_name": "Bob",
                    }
                })),
                "send_text_message" if self.send_error => {
                    Err("群成员已变化，请确认发送: conv_1".to_string())
                }
                "send_text_message" => Ok(json!({
                    "message": {"message_id": "msg_2"},
                    "requires_member_change_confirmation": false,
                })),
                "create_group" => Ok(json!({
                    "group": {"group_id": "grp_1", "conversation_id": "conv_group"},
                    "conversation": {"conversation_id": "conv_group"},
                })),
                "save_draft" => Ok(json!({"saved": true})),
                _ => Ok(json!({})),
            }
        }
    }

    #[test]
    fn chat_messages_are_compact_clickable_message_items() {
        let state = State {
            route: "chat".into(),
            id: "conv_1".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        let view = render(&state, &mut db).expect("chat render");
        let items = view["items"].as_array().expect("items");
        let message = items
            .iter()
            .find(|item| item["type"] == "message")
            .expect("message item");
        assert_eq!(message["text"], "真实正文");
        assert_eq!(message["detail"], "Bob · 已送达");
        assert_eq!(message["timestamp_ms"], 123);
        assert_eq!(message["mine"], false);
        assert_eq!(message["avatar_text"], "B");
        assert_eq!(message["action"], "chat.delivery");
        assert_eq!(message["params"]["message_id"], "msg_1");
        assert!(!items
            .iter()
            .any(|item| { item["type"] == "button" && item["action"] == "chat.cancel_pending" }));
        assert!(items.iter().any(|item| {
            item["type"] == "text"
                && item["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("成员已加入群聊")
        }));
        assert_eq!(message["copy_text"], "真实正文");
        assert!(db.calls.iter().any(|call| call == "mark_conversation_read"));
        assert!(!db.calls.iter().any(|call| call.contains("read_receipt")));
        assert!(!items.iter().any(|item| item["action"] == "chat.delivery"
            && item["params"]["message_id"] == "msg_system"));
        assert_eq!(state.route, "chat");
    }

    #[test]
    fn search_renders_real_hits_as_conversation_links() {
        let state = State {
            route: "messages".into(),
            draft: "needle".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        let view = render(&state, &mut db).expect("messages render");
        let items = view["items"].as_array().expect("items");
        let hit = items
            .iter()
            .find(|item| item["type"] == "button" && item["params"]["id"] == "conv_1")
            .expect("search hit link");
        assert!(hit["text"].as_str().unwrap().contains("needle 正文"));
        assert_eq!(hit["params"]["route"], "chat");
        assert!(db.calls.iter().any(|cmd| cmd == "search_local_messages"));
    }

    #[test]
    fn membership_error_requires_second_explicit_send_and_then_clears_draft() {
        let mut state = State {
            route: "chat".into(),
            id: "conv_1".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        db.send_error = true;
        act(
            &mut state,
            &mut db,
            "chat.send",
            &json!({"draft": "待确认正文", "params": {"conversation_id": "conv_1"}}),
        )
        .expect("membership error is rendered as confirmation state");
        assert_eq!(state.confirm, "群成员已变化，请确认发送。");
        assert_eq!(state.draft, "待确认正文");
        assert!(!db.calls.iter().any(|cmd| cmd == "save_draft"));

        db.send_error = false;
        act(
            &mut state,
            &mut db,
            "chat.confirm_send",
            &json!({"draft": "待确认正文", "params": {"conversation_id": "conv_1"}}),
        )
        .expect("explicit confirmation");
        assert!(state.confirm.is_empty());
        assert!(state.draft.is_empty());
        assert_eq!(
            db.calls
                .iter()
                .filter(|cmd| cmd.as_str() == "send_text_message")
                .count(),
            2
        );
        assert!(db.calls.iter().any(|cmd| cmd == "save_draft"));
    }

    #[test]
    fn delivery_detail_limits_actions_to_current_state() {
        let mut state = State {
            route: "chat".into(),
            id: "conv_1".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        act(&mut state, &mut db, "chat.delivery", &json!({"params":{"message_id":"msg_1"}}))
            .expect("open message details");
        assert_eq!(state.route, "message_detail");
        assert_eq!(state.id, "msg_1");
        let pending = render(&state, &mut db).expect("pending detail");
        let pending_items = pending["items"].as_array().expect("pending items");
        assert!(pending_items
            .iter()
            .any(|item| item["action"] == "chat.cancel_pending"));
        assert!(!pending_items
            .iter()
            .any(|item| item["action"] == "chat.resend"));

        let mut expired_db = FakeBackend {
            delivery_state: "expired_unconfirmed".to_string(),
            ..FakeBackend::new()
        };
        let expired = render(&state, &mut expired_db).expect("expired detail");
        let expired_items = expired["items"].as_array().expect("expired items");
        assert!(expired_items
            .iter()
            .any(|item| item["action"] == "chat.resend"));
        assert!(!expired_items
            .iter()
            .any(|item| item["action"] == "chat.cancel_pending"));
    }

    #[test]
    fn create_group_navigates_to_conversation_id_not_group_id() {
        let mut state = State {
            route: "new_group".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        act(
            &mut state,
            &mut db,
            "chat.create_group",
            &json!({
                "group_name": "测试群",
                "invitee:contact_1": true,
            }),
        )
        .expect("create group");
        assert_eq!(state.route, "chat");
        assert_eq!(state.id, "conv_group");
        assert_ne!(state.id, "grp_1");
    }

    #[test]
    fn older_messages_keep_the_backend_oldest_cursor_and_latest_resets_it() {
        let state = State {
            route: "chat".into(),
            id: "conv_1".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        render(&state, &mut db).expect("latest page");
        assert_eq!(db.message_before.last(), Some(&None));

        let mut state = state;
        act(&mut state, &mut db, "chat.more_messages", &json!({"before_seq": 40, "visible_latest": 40}))
            .expect("older page action");
        assert_eq!(state.page, 40);
        let older = render(&state, &mut db).expect("older page");
        assert!(db.message_before.contains(&Some(40)));
        assert_eq!(state.message_upper_bound, Some(41));
        assert_eq!(older["items"].as_array().unwrap().iter().filter(|i| i["type"] == "message").count(), 2);

        act(&mut state, &mut db, "chat.latest_messages", &json!({})).expect("latest action");
        render(&state, &mut db).expect("latest page again");
        assert!(state.message_cursors.is_empty());
        assert_eq!(db.message_before.last(), Some(&None));
    }

    #[test]
    fn inactive_group_hides_composer_and_management_actions() {
        let state = State {
            route: "chat".into(),
            id: "conv_group".into(),
            ..State::default()
        };
        let mut db = FakeBackend {
            group_state: Some("removed".into()),
            group_can_send: Some(false),
            ..FakeBackend::new()
        };
        let view = render(&state, &mut db).expect("group chat render");
        let items = view["items"].as_array().expect("items");
        assert!(!items.iter().any(|item| item["key"] == "draft"));
        assert!(!items.iter().any(|item| item["action"] == "chat.send"));
        assert!(items.iter().any(|item| item["text"] == "你已被移出此群聊，不能发送新消息。"));

        let group_state = State {
            route: "group".into(),
            id: "grp_1".into(),
            ..State::default()
        };
        let group_view = render(&group_state, &mut db).expect("group detail render");
        let group_items = group_view["items"].as_array().expect("group items");
        assert!(!group_items.iter().any(|item| item["action"] == "chat.invite"));
        assert!(!group_items.iter().any(|item| item["action"] == "chat.remove_member"));
    }

    #[test]
    fn group_creation_rejects_more_than_nineteen_invitees() {
        let mut args = json!({"group_name": "超限群"});
        let obj = args.as_object_mut().expect("object");
        for n in 0..20 {
            obj.insert(format!("invitee:contact_{n}"), json!(true));
        }
        let mut state = State {
            route: "new_group".into(),
            ..State::default()
        };
        let mut db = FakeBackend::new();
        let error = act(&mut state, &mut db, "chat.create_group", &args).expect_err("capacity");
        assert!(error.contains("最多 20 人"));
        assert!(!db.calls.iter().any(|cmd| cmd == "create_group"));
    }
}
