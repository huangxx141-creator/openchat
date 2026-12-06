//! Identity, contacts, relay, invitation, and privacy views for the Android shell.
//!
//! This module only maps core commands to the small view-model consumed by the
//! Flutter shell. Provision bundles are input-only and are never rendered back.

use serde_json::{Map, Value, json};

use super::*;

fn data(value: Value) -> Value {
    value.get("data").cloned().unwrap_or(value)
}

fn call(db: &mut dyn Backend, command: &str, args: Value) -> Result<Value, String> {
    db.call(command, args).map(data)
}

fn string(args: &Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        args.get(*name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn bool_arg(args: &Value, names: &[&str]) -> Option<bool> {
    names
        .iter()
        .find_map(|name| args.get(*name).and_then(Value::as_bool))
}

fn text(items: &mut Vec<Value>, value: impl Into<String>) {
    items.push(json!({"type":"text", "text":value.into()}));
}

fn button(items: &mut Vec<Value>, label: impl Into<String>, action: &str, p: Value) {
    let mut item = json!({"type":"button", "text":label.into(), "action":action});
    if let Some(obj) = p.as_object() {
        if !obj.is_empty() {
            item["params"] = Value::Object(obj.clone());
        }
    }
    items.push(item);
}

fn input(
    items: &mut Vec<Value>,
    key: &str,
    label: &str,
    value: Option<&str>,
    sensitive: bool,
    multiline: bool,
) {
    let mut item =
        json!({"type":"input", "key":key, "label":label, "sensitive":sensitive, "multiline":multiline});
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        item["value"] = Value::String(value.to_owned());
    }
    items.push(item);
}

fn copy(items: &mut Vec<Value>, label: impl Into<String>, value: &str) {
    if !value.is_empty() {
        items.push(json!({"type":"copy", "text":label.into(), "value":value}));
    }
}

fn qr(items: &mut Vec<Value>, code: &str) {
    if !code.is_empty() {
        items.push(json!({"type":"qr", "value":code}));
    }
}

fn identity(value: &Value) -> Option<&Value> {
    value.get("identity").filter(|v| !v.is_null())
}

fn contact<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    value
        .get("contacts")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter().find(|item| {
                item.get("identity_id").and_then(Value::as_str) == Some(id)
                    || item.get("contact_id").and_then(Value::as_str) == Some(id)
            })
        })
}

fn relay<'a>(value: &'a Value, id: &str) -> Option<&'a Value> {
    value
        .get("relays")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .find(|item| item.get("relay_id").and_then(Value::as_str) == Some(id))
        })
}

fn render_onboarding(items: &mut Vec<Value>, db: &mut dyn Backend) -> Result<(), String> {
    let result = call(db, "get_identity", json!({}))?;
    match identity(&result) {
        Some(id) => {
            text(
                items,
                format!(
                    "已准备好：{}",
                    id.get("display_name")
                        .and_then(Value::as_str)
                        .unwrap_or("OpenChat")
                ),
            );
            text(items, "身份私钥仅保存在本机安全存储中。");
            button(items, "进入联系人", "open", json!({"route":"contacts"}));
            button(items, "查看我的身份", "open", json!({"route":"me"}));
        }
        None => {
            text(items, "先创建本机身份，再开始加友和聊天。");
            input(items, "display_name", "昵称", None, false, false);
            button(items, "创建身份", "people.identity.create", json!({}));
        }
    }
    Ok(())
}

fn render_contacts(items: &mut Vec<Value>, db: &mut dyn Backend) -> Result<(), String> {
    let result = call(db, "list_contacts", json!({}))?;
    let list = result
        .get("contacts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        text(items, "还没有联系人。");
    }
    for item in list {
        let id = item
            .get("identity_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = item
            .get("display_name")
            .or_else(|| item.get("nickname"))
            .and_then(Value::as_str)
            .unwrap_or("未命名联系人");
        let state = item
            .get("trust_state")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        button(
            items,
            format!("{} · {}", name, status_label(state)),
            "open",
            json!({"route":"contact", "id":id}),
        );
    }
    button(items, "添加联系人", "open", json!({"route":"contact_add"}));
    button(items, "待处理邀请", "open", json!({"route":"invites"}));
    button(items, "管理驿站", "open", json!({"route":"relays"}));
    Ok(())
}

fn render_contact(items: &mut Vec<Value>, db: &mut dyn Backend, id: &str) -> Result<(), String> {
    let result = call(db, "list_contacts", json!({}))?;
    let Some(item) = contact(&result, id) else {
        text(items, "联系人不存在或已被删除。");
        return Ok(());
    };
    let name = item
        .get("display_name")
        .and_then(Value::as_str)
        .unwrap_or("未命名联系人");
    text(items, name);
    text(
        items,
        format!(
            "信任状态：{}",
            status_label(item.get("trust_state")
                .and_then(Value::as_str)
                .unwrap_or("unknown"))
        ),
    );
    if let Some(fp) = item.get("safety_fingerprint").and_then(Value::as_str) {
        text(items,format!("安全指纹：{fp}"));
        copy(items, "安全指纹（手动复制）", fp);
    }
    if let Some(fp) = item
        .get("pending_new_safety_fingerprint")
        .and_then(Value::as_str)
    {
        text(items, format!("检测到新的安全指纹，请与对方核对：{fp}"));
        copy(items, "待确认指纹（手动复制）", fp);
        button(
            items,
            "确认新指纹",
            "people.contact.verify",
            json!({"identity_id":id, "expected_fingerprint":fp}),
        );
    } else if item
        .get("blocked")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        button(
            items,
            "解除屏蔽",
            "people.contact.unblock",
            json!({"identity_id":id}),
        );
    } else {
        button(
            items,
            "验证安全指纹",
            "people.contact.verify",
            json!({"identity_id":id}),
        );
        button(
            items,
            "屏蔽联系人",
            "people.contact.block",
            json!({"identity_id":id}),
        );
    }
    button(
        items,
        "删除联系人",
        "people.contact.delete",
        json!({"identity_id":id}),
    );
    if let Some(conv) = item.get("conversation_id").and_then(Value::as_str) {
        button(
            items,
            "打开聊天",
            "open",
            json!({"route":"chat", "id":conv}),
        );
    }
    Ok(())
}

fn render_invites(items: &mut Vec<Value>, db: &mut dyn Backend) -> Result<(), String> {
    let result = call(db, "list_pending_invites", json!({}))?;
    let list = result
        .get("invites")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        text(items, "没有待处理邀请。");
    }
    for invite in list {
        // The core list also contains our pending outgoing requests. Only
        // incoming rows are actionable from this page.
        let raw_kind = invite
            .get("raw_kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if raw_kind != "contact_incoming" && raw_kind != "group_incoming" {
            continue;
        }
        let id = invite
            .get("invite_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let kind = invite
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let name = invite
            .get("peer_display_name")
            .or_else(|| invite.get("from_nickname"))
            .and_then(Value::as_str)
            .unwrap_or("未知联系人");
        let group = invite
            .get("group_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        text(
            items,
            if kind == "group_invite" {
                format!("群邀请：{} · {}", group, name)
            } else {
                format!("加友请求：{}", name)
            },
        );
        if kind == "group_invite" {
            button(
                items,
                "接受入群",
                "people.group.invite.accept",
                json!({"invite_id":id, "group_id":invite.get("group_id").cloned().unwrap_or(Value::Null)}),
            );
            button(
                items,
                "拒绝入群",
                "people.group.invite.reject",
                json!({"invite_id":id, "group_id":invite.get("group_id").cloned().unwrap_or(Value::Null)}),
            );
        } else {
            button(
                items,
                "接受加友",
                "people.contact.request.accept",
                json!({"invite_id":id}),
            );
            button(
                items,
                "拒绝加友",
                "people.contact.request.reject",
                json!({"invite_id":id}),
            );
        }
    }
    Ok(())
}

fn render_relays(items: &mut Vec<Value>, db: &mut dyn Backend) -> Result<(), String> {
    let result = call(db, "list_relays", json!({}))?;
    let list = result
        .get("relays")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if list.is_empty() {
        text(
            items,
            "尚未配置驿站。请导入运营方签发给本设备的授权 bundle。",
        );
    }
    for item in list {
        let id = item
            .get("relay_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let state = item
            .get("health_status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        button(
            items,
            format!("{} · {}", id, status_label(state)),
            "open",
            json!({"route":"relay", "id":id}),
        );
    }
    button(items, "导入驿站授权", "open", json!({"route":"relay_add"}));
    button(items, "向联系人发布最新收件地址", "people.relay.publish_route", json!({}));
    Ok(())
}

fn render_relay(items: &mut Vec<Value>, db: &mut dyn Backend, id: &str) -> Result<(), String> {
    let result = call(db, "list_relays", json!({}))?;
    let Some(item) = relay(&result, id) else {
        text(items, "驿站不存在。");
        return Ok(());
    };
    text(items, format!("驿站：{}", id));
    if let Some(url) = item.get("base_url").and_then(Value::as_str) {
        text(items, format!("地址：{}", url));
    }
    text(
        items,
        format!(
            "状态：{}",
            status_label(item.get("health_status")
                .and_then(Value::as_str)
                .unwrap_or("unknown"))
        ),
    );
    let enabled = item
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    button(
        items,
        if enabled {
            "停用驿站"
        } else {
            "启用驿站"
        },
        "people.relay.enabled",
        json!({"relay_id":id, "enabled":!enabled}),
    );
    button(
        items,
        "检查连接",
        "people.relay.check",
        json!({"relay_id":id}),
    );
    button(
        items,
        "移除驿站",
        "people.relay.remove",
        json!({"relay_id":id}),
    );
    Ok(())
}

fn render_me(items: &mut Vec<Value>, db: &mut dyn Backend) -> Result<(), String> {
    let result = call(db, "get_identity", json!({}))?;
    let Some(id) = identity(&result) else {
        text(items, "还没有本机身份。");
        button(items, "开始设置", "open", json!({"route":"onboarding"}));
        return Ok(());
    };
    text(
        items,
        format!(
            "昵称：{}",
            id.get("display_name")
                .and_then(Value::as_str)
                .unwrap_or("未命名")
        ),
    );
    if let Some(device_id) = id.get("device_id").and_then(Value::as_str) {
        copy(items, "设备 ID（手动复制给节点签发方）", device_id);
    }
    if let Some(fp) = id.get("safety_fingerprint").and_then(Value::as_str) {
        text(items, format!("本机安全指纹：{fp}"));
        copy(items, "本机安全指纹（手动复制）", fp);
    }
    input(
        items,
        "display_name",
        "修改昵称",
        id.get("display_name").and_then(Value::as_str),
        false,
        false,
    );
    button(items, "保存昵称", "people.identity.rename", json!({}));
    button(items, "隐私设置", "open", json!({"route":"privacy"}));
    button(items, "驿站设置", "open", json!({"route":"relays"}));
    button(items, "我的邀请二维码", "open", json!({"route":"my_invite"}));
    let status=call(db,"get_sync_status",json!({}))?;
    let offline=status["offline"].as_bool().unwrap_or(false);
    button(items,if offline {"恢复联网"} else {"暂时离线"}, "people.network",json!({"offline":!offline}));
    Ok(())
}

fn render_privacy(items: &mut Vec<Value>, _db: &mut dyn Backend) -> Result<(), String> {
    #[cfg(target_os = "ios")]
    {
        text(items, "系统截屏无法由 App 禁止；切到后台时会遮挡内容，录屏时会遮挡敏感内容。通知仅显示「收到新消息」，不显示昵称、群名或正文。");
        text(items, "重新进入敏感页面需要系统身份验证。卸载后原聊天记录不可恢复。");
    }
    #[cfg(not(target_os = "ios"))]
    {
    text(items, "已禁止截屏和录屏。通知仅显示「收到新消息」，不显示昵称、群名或正文。");
    text(items, "重新进入敏感页面需要系统身份验证。卸载后无法找回本机密钥和聊天记录。");
    }
    items.push(json!({"type":"notification_access","text":"系统通知设置"}));
    Ok(())
}

fn render_contact_add(items: &mut Vec<Value>, s: &State) {
    text(
        items,
        "使用对方分享的专用邀请口令加友。OpenChat 不打开外部网址。",
    );
    input(items, "invite_code", "邀请口令", Some(&s.draft), true, true);
    items.push(json!({"type":"scan", "key":"invite_code", "text":"扫一扫"}));
    button(
        items,
        "预览邀请",
        "people.contact.invite.preview",
        json!({}),
    );
    button(
        items,
        "我的邀请二维码",
        "open",
        json!({"route":"my_invite"}),
    );
}

fn render_contact_preview(
    items: &mut Vec<Value>,
    db: &mut dyn Backend,
    s: &State,
) -> Result<(), String> {
    let code = s.draft.trim();
    if code.is_empty() {
        text(items, "没有待预览的邀请口令。");
        return Ok(());
    }
    let result = call(db, "preview_contact_invite", json!({"invite_code":code}))?;
    let status = result
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("invalid_format");
    text(items, format!("邀请状态：{}", status_label(status)));
    if let Some(message) = result.get("error_message").and_then(Value::as_str) {
        text(items, message);
    }
    if let Some(name) = result.get("inviter_display_name").and_then(Value::as_str) {
        text(items, format!("来自：{}", name));
    }
    if let Some(fp) = result.get("safety_fingerprint").and_then(Value::as_str) {
        text(items,format!("对方安全指纹：{fp}"));
        copy(items, "对方安全指纹（手动复制）", fp);
    }
    if status == "valid" {
        button(
            items,
            "发送加友请求",
            "people.contact.request.send",
            json!({"invite_code":code}),
        );
    }
    button(
        items,
        "返回添加联系人",
        "open",
        json!({"route":"contact_add"}),
    );
    Ok(())
}

fn render_relay_add(items: &mut Vec<Value>) {
    text(
        items,
        "仅导入运营方签发给本设备的授权 bundle，单独地址不会授予收件权。",
    );
    input(items, "bundle_json", "驿站授权 bundle", None, true, true);
    input(items, "priority", "优先级（可选）", Some("0"), false, false);
    button(items, "导入授权", "people.relay.add", json!({}));
}

fn render_invite(items: &mut Vec<Value>, s: &State) {
    text(items, "这是一次性加友邀请口令，仅通过可信渠道分享。");
    if !s.draft.is_empty() {
        copy(items, "邀请口令（手动复制）", &s.draft);
        qr(items, &s.draft);
    }
    button(
        items,
        if s.draft.is_empty() { "生成邀请" } else { "重新生成邀请" },
        "people.contact.invite.create",
        json!({}),
    );
    button(items, "补充节点签发的邀请名额", "open", json!({"route":"relay_add"}));
}

pub(super) fn status_label(s: &str) -> &'static str {
    match s {
        "owner"=>"群主", "member"=>"成员", "active"=>"在群中", "leave_pending"=>"正在退出", "left"=>"已退出",
        "removed"=>"已移出", "epoch_gap_unrecoverable"=>"需重新邀请", "pending"=>"待处理", "accepted"=>"已接受",
        "rejected"=>"已拒绝", "cancelled"=>"已取消", "degraded"=>"服务降级", "ok"=>"可连接",
        "verified"=>"已验证", "identity_changed"=>"指纹已变化，请重新核对", "blocked"=>"已拉黑",
        "healthy"=>"可连接", "unreachable"=>"暂不可达", "valid"=>"可用", "expired"=>"已过期",
        "already_used"=>"已使用", "external_url_blocked"=>"不支持外部网址", "invalid_format"=>"格式无效",
        "invalid_signature"=>"签名无效", _=>"待核实",
    }
}

pub(super) fn render(s: &State, db: &mut dyn Backend) -> Result<Value, String> {
    // Auth-gated by the shell (before `open` reaches this renderer):
    // `my_invite`, `relay_add`, `relays`, `device`, `privacy`, and
    // `contact_preview` (the latter contains a copied invite token).
    let mut items = Vec::new();
    match s.route.as_str() {
        "onboarding" => render_onboarding(&mut items, db)?,
        "contacts" => render_contacts(&mut items, db)?,
        "contact" => render_contact(&mut items, db, &s.id)?,
        "contact_add" => render_contact_add(&mut items, s),
        "contact_preview" => render_contact_preview(&mut items, db, s)?,
        "my_invite" => render_invite(&mut items, s),
        "invites" => render_invites(&mut items, db)?,
        "relays" => render_relays(&mut items, db)?,
        "relay" => render_relay(&mut items, db, &s.id)?,
        "relay_add" => render_relay_add(&mut items),
        "me" => render_me(&mut items, db)?,
        "device" => render_me(&mut items, db)?,
        "privacy" => render_privacy(&mut items, db)?,
        _ => {
            text(&mut items, "页面不存在。");
            button(
                &mut items,
                "返回联系人",
                "open",
                json!({"route":"contacts"}),
            );
        }
    }
    Ok(json!({"title": match s.route.as_str() {
        "onboarding" => "开始使用", "contacts" => "联系人", "contact" => "联系人详情", "contact_add" => "添加联系人",
        "my_invite" => "我的邀请", "invites" => "待处理邀请", "relays" | "relay" | "relay_add" => "驿站",
        "contact_preview" => "邀请预览",
        "me" | "device" => "我", "privacy" => "隐私", _ => "OpenChat",
    }, "items": items}))
}

fn required(args: &Value, names: &[&str]) -> Result<String, String> {
    string(args, names).ok_or_else(|| format!("缺少必填参数：{}", names.join(" / ")))
}

fn bundle_arg(args: &Value) -> Result<Value, String> {
    if let Some(value) = args.get("bundle_json").and_then(Value::as_str) {
        if value.trim().is_empty() {
            return Err("缺少必填参数：bundle_json".into());
        }
        return Ok(Value::String(value.to_owned()));
    }
    args.get("bundle")
        .filter(|value| value.is_object())
        .cloned()
        .ok_or_else(|| "缺少必填参数：bundle_json / bundle".into())
}

pub(super) fn act(
    s: &mut State,
    db: &mut dyn Backend,
    action: &str,
    v: &Value,
) -> Result<(), String> {
    match action {
        "people.network"=>{
            let offline=v["offline"].as_bool().ok_or("无效的网络选项")?;
            call(db,"set_offline_mode",json!({"offline":offline}))?;
            if !offline {call(db,"sync_now",json!({}))?;}
            s.notice=if offline {"已暂时离线"}else{"已恢复联网"}.into();
        }
        "people.identity.create" => {
            let name = required(v, &["display_name", "nickname"])?;
            call(db, "create_identity", json!({"display_name":name}))?;
            s.notice = "本机身份已创建。".into();
            s.go("me", "");
        }
        "people.identity.rename" => {
            let name = required(v, &["display_name", "nickname"])?;
            call(db, "update_display_name", json!({"display_name":name}))?;
            s.notice = "昵称已更新。".into();
            s.go("me", "");
        }
        "people.contact.invite.create" => {
            let result = call(db, "create_contact_invite", json!({}))?;
            let code = result
                .get("invite")
                .and_then(|i| i.get("invite_code"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if code.is_empty() {
                return Err("核心未返回邀请口令".into());
            }
            s.draft = code.to_owned();
            s.notice = "邀请已生成；请通过可信渠道手动复制。".into();
            s.route = "my_invite".into();
            s.id.clear();
            s.page = 0;
            s.confirm.clear();
        }
        "people.contact.invite.preview" => {
            let code = required(v, &["invite_code", "raw_token"])?;
            let result = call(db, "preview_contact_invite", json!({"invite_code":code}))?;
            s.go("contact_preview","");
            s.draft = code;
            s.notice = result
                .get("error_message")
                .and_then(Value::as_str)
                .or_else(|| result.get("status").and_then(Value::as_str))
                .unwrap_or("已完成预览")
                .to_owned();
        }
        "people.contact.request.send" => {
            let code = required(v, &["invite_code", "raw_token"])?;
            call(db, "send_contact_request", json!({"invite_code":code}))?;
            s.notice = "加友请求已发送，等待对方确认。".into();
            s.go("contacts", "");
        }
        "people.contact.request.accept" => {
            let id = required(v, &["invite_id", "request_id"])?;
            call(db, "accept_contact_request", json!({"invite_id":id}))?;
            s.notice = "已接受加友请求。".into();
            s.go("contacts", "");
        }
        "people.contact.request.reject" => {
            let id = required(v, &["invite_id", "request_id"])?;
            call(db, "reject_contact_request", json!({"invite_id":id}))?;
            s.notice = "已拒绝加友请求。".into();
            s.go("invites", "");
        }
        "people.contact.verify" => {
            let id = required(v, &["identity_id", "contact_id"])?;
            let mut args = json!({"identity_id":id});
            if let Some(fp) = string(v, &["expected_fingerprint", "safety_fingerprint"]) {
                args["expected_fingerprint"] = Value::String(fp);
            }
            call(db, "verify_contact_fingerprint", args)?;
            s.notice = "安全指纹已验证。".into();
        }
        "people.contact.block" | "people.contact.unblock" | "people.contact.delete" => {
            let id = required(v, &["identity_id", "contact_id"])?;
            let command = match action {
                "people.contact.block" => "block_contact",
                "people.contact.unblock" => "unblock_contact",
                _ => "delete_contact",
            };
            call(db, command, json!({"identity_id":id}))?;
            s.notice = if command == "delete_contact" {
                "联系人已删除。"
            } else {
                "联系人状态已更新。"
            }
            .into();
            s.go("contacts", "");
        }
        "people.group.invite.accept" | "people.group.invite.reject" => {
            let invite_id = required(v, &["invite_id", "request_id"])?;
            let command = if action.ends_with("accept") {
                "accept_group_invite"
            } else {
                "reject_group_invite"
            };
            let mut args = json!({"invite_id":invite_id});
            if let Some(group_id) = string(v, &["group_id"]) {
                args["group_id"] = Value::String(group_id);
            }
            call(db, command, args)?;
            s.notice = if command == "accept_group_invite" {
                "已接受入群邀请。"
            } else {
                "已拒绝入群邀请。"
            }
            .into();
            s.go("invites", "");
        }
        "people.relay.add" => {
            let bundle = bundle_arg(v)?;
            let priority = string(v, &["priority"])
                .and_then(|p| p.parse::<u8>().ok())
                .unwrap_or(0);
            let key = if bundle.is_string() {
                "bundle_json"
            } else {
                "bundle"
            };
            let mut args = Map::new();
            args.insert(key.into(), bundle);
            args.insert("priority".into(), json!(priority));
            call(db, "upsert_relay", Value::Object(args))?;
            s.notice = "驿站授权已导入。".into();
            s.go("relays", "");
        }
        "people.relay.enabled" => {
            let id = required(v, &["relay_id"])?;
            let enabled =
                bool_arg(v, &["enabled"]).ok_or_else(|| "缺少 enabled 参数".to_owned())?;
            call(
                db,
                "set_relay_enabled",
                json!({"relay_id":id, "enabled":enabled}),
            )?;
            s.notice = "驿站状态已更新。".into();
        }
        "people.relay.check" => {
            let id = required(v, &["relay_id"])?;
            call(db, "check_relay_health", json!({"relay_id":id}))?;
            s.notice = "已请求连接检查，请查看最新驿站状态。".into();
        }
        "people.relay.remove" => {
            let id = required(v, &["relay_id"])?;
            call(db, "remove_relay", json!({"relay_id":id}))?;
            s.notice = "驿站已移除。".into();
            s.go("relays", "");
        }
        "people.relay.publish_route" => {
            call(db, "publish_relay_route_update", json!({}))?;
            s.notice = "驿站路由已更新。".into();
        }
        _ => return Err(format!("未知 people 操作：{action}")),
    }
    Ok(())
}
