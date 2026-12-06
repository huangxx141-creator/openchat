//! Platform-independent mobile presentation. Views contain display data, never a database key.
use serde_json::{Value, json};
use weiyi_core::WeiYiClient;

mod chat;
mod people;
pub mod qr;

pub trait Backend {
    fn call(&mut self, cmd: &str, args: Value) -> Result<Value, String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Trace(Vec<String>);
    impl Backend for Trace {
        fn call(&mut self, cmd: &str, _: Value) -> Result<Value, String> {
            self.0.push(cmd.into());
            Ok(match cmd {
                "get_identity" => {
                    json!({"identity":{"display_name":"tester","device_id":"test-device"}})
                }
                "list_relays" => json!({"relays":[]}),
                "list_conversations" => json!({"conversations":[]}),
                _ => json!({}),
            })
        }
    }
    #[test]
    fn sensitive_navigation_fails_closed_and_locks_after_background() {
        let (mut s, mut db) = (State::default(), Trace::default());
        let ev = |a: &str| json!({"action":a});
        assert_eq!(s.step(&mut db, &ev("start"))["route"], "messages");
        s.step(&mut db, &ev("auth_ok")); // unsolicited result cannot unlock a future route
        let open = json!({"action":"open","values":{"route":"relays"}});
        assert_eq!(s.step(&mut db, &open)["auth"], true);
        assert!(!db.0.iter().any(|c| c == "list_relays"));
        assert_eq!(s.step(&mut db, &ev("auth_cancel"))["route"], "messages");
        assert_eq!(s.step(&mut db, &open)["auth"], true);
        assert_eq!(s.step(&mut db, &ev("auth_ok"))["route"], "relays");
        assert!(db.0.iter().any(|c| c == "list_relays"));
        s.step(&mut db, &ev("background"));
        assert_eq!(s.step(&mut db, &ev("resume"))["auth"], true);
    }
    #[test]
    fn unseen_actions_do_not_consume_invites_or_send_messages() {
        let (mut s, mut db) = (State::default(), Trace::default());
        s.step(&mut db, &json!({"action":"start"}));
        for a in [
            "people.contact.invite.create",
            "chat.send",
            "chat.confirm_send",
        ] {
            s.step(&mut db, &json!({"action":a,"values":{"draft":"test"}}));
        }
        assert!(
            !db.0
                .iter()
                .any(|c| c == "create_contact_invite" || c == "send_text_message")
        );
    }
}
impl Backend for WeiYiClient {
    fn call(&mut self, cmd: &str, args: Value) -> Result<Value, String> {
        super::dispatch_command(self, cmd, &args).map_err(|e| e.to_string())
    }
}

#[derive(Default)]
pub struct State {
    pub route: String,
    pub id: String,
    pub page: usize,
    pub message_cursors: Vec<i64>,
    pub message_upper_bound: Option<i64>,
    pub notice: String,
    pub draft: String,
    pub confirm: String,
    history: Vec<(String, String)>,
    pending_auth: bool,
    unlocked: bool,
    allowed: std::collections::HashSet<String>,
}
impl State {
    pub fn go(&mut self, route: &str, id: &str) {
        if self.route == route && self.id == id {
            return;
        }
        if !self.route.is_empty() && self.route != "onboarding" {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push((self.route.clone(), self.id.clone()));
        }
        self.enter(route, id);
    }
    fn enter(&mut self, route: &str, id: &str) {
        let in_protected_session = self.unlocked && self.sensitive();
        self.route = route.to_owned();
        self.id = id.to_owned();
        self.page = 0;
        self.message_cursors.clear();
        self.message_upper_bound = None;
        self.notice.clear();
        self.draft.clear();
        self.confirm.clear();
        self.unlocked = in_protected_session && self.sensitive();
        self.pending_auth = false;
    }
    fn back(&mut self) {
        let (r, id) = self
            .history
            .pop()
            .unwrap_or_else(|| ("messages".into(), String::new()));
        self.enter(&r, &id);
    }
    fn sensitive(&self) -> bool {
        matches!(
            self.route.as_str(),
            "my_invite"
                | "device"
                | "relays"
                | "relay"
                | "relay_add"
                | "privacy"
                | "contact_preview"
        )
    }
    fn protected(&self) -> bool {
        self.sensitive() && !self.unlocked
    }
    pub fn step(&mut self, db: &mut dyn Backend, event: &Value) -> Value {
        let action = event["action"].as_str().unwrap_or("");
        let v = &event["values"];
        if self.route == "chat" && matches!(action, "back" | "background" | "open") {
            if let Some(body) = v["draft"].as_str() {
                if let Err(e) =
                    db.call("save_draft", json!({"conversation_id":self.id,"body":body}))
                {
                    if action != "background" {
                        self.notice = e;
                        return self.view(db);
                    }
                }
            }
        }
        if action == "background" {
            self.unlocked = false;
            self.pending_auth = false;
            if self.sensitive() {
                self.draft.clear();
                self.confirm.clear();
            }
            return json!({"route":"background","title":"OpenChat","items":[]});
        }
        let result = (|| -> Result<(), String> {
            if self.route.is_empty() || action == "start" {
                let exists = !db.call("get_identity", json!({}))?["identity"].is_null();
                self.history.clear();
                self.enter(if exists { "messages" } else { "onboarding" }, "");
            }
            match action {
                "start" => {}
                "refresh" | "resume" => {
                    if self.route != "onboarding" {
                        let report = db.call("sync_now", json!({}))?;
                        if report["relay_errors"]
                            .as_array()
                            .is_some_and(|r| !r.is_empty())
                        {
                            self.notice = "部分驿站暂不可达".into();
                        }
                    }
                }
                "auth_ok" if self.pending_auth => {
                    self.pending_auth = false;
                    self.unlocked = true;
                }
                "auth_cancel" if self.pending_auth => {
                    self.back();
                    self.notice = "已取消系统验证".into();
                }
                "back" if self.route != "onboarding" => self.back(),
                "open" if self.route != "onboarding" => {
                    let dest = v["route"].as_str().ok_or("没有目标页面")?;
                    if dest == "onboarding" {
                        return Err("已有本机身份".into());
                    }
                    self.go(dest, v["id"].as_str().unwrap_or(""));
                    if matches!(dest, "messages" | "contacts" | "me") {
                        self.history.clear();
                    }
                }
                a if a.starts_with("chat.")
                    && self.allowed.contains(a)
                    && !self.protected()
                    && self.route != "onboarding" =>
                {
                    self.notice.clear();
                    chat::act(self, db, a, v)?;
                }
                a if a.starts_with("people.") && self.allowed.contains(a) && !self.protected() => {
                    self.notice.clear();
                    people::act(self, db, a, v)?;
                }
                _ => {}
            }
            Ok(())
        })();
        let ok = result.is_ok();
        if let Err(e) = result {
            self.notice = e;
        }
        let mut view = self.view(db);
        if ok
            && matches!(action, "chat.send" | "chat.confirm_send")
            && self.confirm.is_empty()
            && self.draft.is_empty()
        {
            view["clear_inputs"] = json!(true);
        }
        view
    }
    fn view(&mut self, db: &mut dyn Backend) -> Value {
        if self.protected() {
            self.pending_auth = true;
            self.allowed.clear();
            return json!({"auth":true,"route":self.route,"title":"系统身份验证","items":[]});
        }
        let view = if matches!(
            self.route.as_str(),
            "messages" | "chat" | "new_group" | "group" | "message_detail"
        ) {
            chat::render(self, db)
        } else {
            people::render(self, db)
        };
        let mut view = view.unwrap_or_else(|e| json!({"title":"OpenChat","notice":e,"items":[]}));
        if view["notice"].is_null() {
            view["notice"] = json!(self.notice);
        }
        view["route"] = json!(self.route);
        view["id"] = json!(self.id);
        view["root"] = json!(self.history.is_empty());
        if let Some(items)=view["items"].as_array_mut(){
            for item in items{
                if item["action"]=="chat.remove_member" {
                    let who=item["text"].as_str().unwrap_or("移除该成员");
                    item["confirm"]=json!(format!("{who}？移除后对方不能读取新消息，无法删除对方手机已存记录。"));
                    continue;
                }
                let question=match item["action"].as_str(){
                    Some("chat.delete_local")=>Some("仅从这台设备删除此消息？"),
                    Some("chat.leave_group")=>Some("确认申请退出此群聊？"),
                    Some("people.contact.delete")=>Some("删除此联系人？"),
                    Some("people.relay.remove")=>Some("移除此驿站？"),
                    Some("people.contact.verify")=>Some("已通过可信渠道核对过对方的安全指纹？"),
                    _=>None
                };
                if let Some(q)=question {item["confirm"]=json!(q);}
            }
        }
        self.allowed = view["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i["action"].as_str().map(str::to_owned))
            .collect();
        view
    }
}
