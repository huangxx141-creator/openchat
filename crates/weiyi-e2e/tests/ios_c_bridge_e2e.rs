#![cfg(feature = "ios-bridge")]

//! Host-only exercise of the iOS C ABI against the real two-relay fixture.
//!
//! `weiyi_core_init` is used once as a host fixture initializer so the
//! self-signed test CA can be installed in the same handle shape as the iOS
//! target. Every client event after that boundary goes through
//! `openchat_ios_step`; this test never uses the generic command dispatcher.

use std::{
    ffi::{CStr, CString},
    ptr, thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use weiyi_core::SqlCipherKey;
use weiyi_e2e::DualRelayEnv;
use weiyi_ffi::{
    WeiYiClientHandle,
    ios::{openchat_ios_close, openchat_ios_step},
    weiyi_core_free_string, weiyi_core_init,
};
use weiyi_relay::{config::RelayConfig, provision};

struct IosApp {
    handle: *mut WeiYiClientHandle,
}

impl Drop for IosApp {
    fn drop(&mut self) {
        openchat_ios_close(self.handle);
        self.handle = ptr::null_mut();
    }
}

impl IosApp {
    fn init(env: &DualRelayEnv, name: &str) -> Self {
        let config = json!({
            "db_path": env.temp_dir.path().join(format!("ios-c-{name}.sqlite")),
            "db_key_hex": SqlCipherKey::generate().to_hex(),
            "extra_ca_pem": std::str::from_utf8(&env.tls.cert_pem).unwrap(),
        });
        let raw = CString::new(config.to_string()).unwrap();
        let mut error = ptr::null_mut();
        let handle = weiyi_core_init(raw.as_ptr(), &mut error);
        if handle.is_null() {
            let detail = if error.is_null() {
                "no error payload".to_owned()
            } else {
                let value = unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned();
                weiyi_core_free_string(error);
                value
            };
            panic!("host fixture init failed for {name}: {detail}");
        }
        let app = Self { handle };
        let onboarding = app.event("start", json!({}));
        assert_eq!(onboarding["route"], "onboarding");
        let created = app.event("people.identity.create", json!({"display_name": name}));
        assert_eq!(created["route"], "me");
        let device_id =
            copy_value(&created, "设备 ID").expect("iOS view must expose device ID copy value");
        app.install_relays(env, &device_id);
        app.event("start", json!({}));
        app
    }

    fn event(&self, action: &str, values: Value) -> Value {
        let event = CString::new(json!({"action": action, "values": values}).to_string()).unwrap();
        let output = openchat_ios_step(self.handle, event.as_ptr());
        assert!(!output.is_null(), "iOS C step returned NULL for {action}");
        let raw = unsafe { CStr::from_ptr(output) }
            .to_string_lossy()
            .into_owned();
        weiyi_core_free_string(output);
        serde_json::from_str(&raw)
            .unwrap_or_else(|err| panic!("invalid iOS C view for {action}: {err}"))
    }

    fn install_relays(&self, env: &DualRelayEnv, device_id: &str) {
        let mailbox = format!("ios-c-mailbox-{}", uuid::Uuid::new_v4().simple());
        let temp_mailbox = format!("ios-c-invite-{}", uuid::Uuid::new_v4().simple());
        for (priority, (relay_id, url, key)) in [
            ("relay-n1-selfhost", &env.n1_url, &env.n1_key),
            ("relay-n2-selfhost", &env.n2_url, &env.n2_key),
        ]
        .into_iter()
        .enumerate()
        {
            let config =
                RelayConfig::for_test_with_key(relay_id, env.temp_dir.path().into(), key.clone());
            let bundle = provision::issue(
                &config,
                url,
                device_id,
                Some(mailbox.clone()),
                Some(temp_mailbox.clone()),
            )
            .unwrap();
            let mut relays = self.event("open", json!({"route": "relays"}));
            if relays["auth"] == true {
                relays = self.event("auth_ok", json!({}));
            }
            assert_eq!(relays["route"], "relays");
            let mut add = self.event("open", json!({"route": "relay_add"}));
            if add["auth"] == true {
                add = self.event("auth_ok", json!({}));
            }
            assert_eq!(add["route"], "relay_add");
            let imported = self.event(
                "people.relay.add",
                json!({
                    "bundle_json": serde_json::to_string(&bundle).unwrap(),
                    "priority": priority.to_string()
                }),
            );
            assert_eq!(imported["route"], "relays");
        }

        let relays = self.event("open", json!({"route": "relays"}));
        let relay_buttons: Vec<Value> = relays["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| {
                item["type"] == "button"
                    && item["action"] == "open"
                    && item["params"]["route"] == "relay"
            })
            .cloned()
            .collect();
        assert_eq!(
            relay_buttons.len(),
            2,
            "host fixture must install both HTTPS relays"
        );
        for button in relay_buttons {
            let relay_id = button["params"]["id"].as_str().unwrap();
            let detail = self.event("open", button["params"].clone());
            click(
                self,
                &detail,
                "people.relay.check",
                Some("检查连接"),
                json!({}),
            );
            settle(self);
            let checked = self.event("open", json!({"route": "relay", "id": relay_id}));
            assert!(
                checked["items"].as_array().unwrap().iter().any(|item| {
                    item["type"] == "text"
                        && item["text"].as_str().unwrap_or("").contains("状态：可连接")
                }),
                "relay {relay_id} did not pass HTTPS health check"
            );
        }
    }
}

fn copy_value(view: &Value, label: &str) -> Option<String> {
    view["items"].as_array()?.iter().find_map(|item| {
        (item["type"] == "copy" && item["text"].as_str().unwrap_or("").contains(label))
            .then(|| item["value"].as_str().unwrap_or_default().to_owned())
    })
}

fn button(view: &Value, action: &str, text: Option<&str>) -> Value {
    view["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            item["type"] == "button"
                && item["action"] == action
                && text
                    .map(|needle| item["text"].as_str().unwrap_or("").contains(needle))
                    .unwrap_or(true)
        })
        .cloned()
        .unwrap_or_else(|| panic!("missing button {action}"))
}

fn click(app: &IosApp, view: &Value, action: &str, text: Option<&str>, mut values: Value) -> Value {
    let item = button(view, action, text);
    if let Some(params) = item["params"].as_object() {
        for (key, value) in params {
            values[key] = value.clone();
        }
    }
    app.event(action, values)
}

fn open_route(app: &IosApp, view: &Value, route: &str, label: Option<&str>) -> Value {
    let item = view["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            item["type"] == "button"
                && item["action"] == "open"
                && item["params"]["route"] == route
                && label
                    .map(|needle| item["text"].as_str().unwrap_or("").contains(needle))
                    .unwrap_or(true)
        })
        .cloned()
        .unwrap_or_else(|| panic!("missing route {route}"));
    app.event("open", item["params"].clone())
}

fn refresh(app: &IosApp) {
    app.event("refresh", json!({}));
}

fn settle(app: &IosApp) {
    for _ in 0..40 {
        app.event("refresh", json!({}));
        thread::sleep(Duration::from_millis(25));
    }
}

fn has_action(view: &Value, action: &str) -> bool {
    view["items"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["action"] == action))
}

fn wait_for_invite(app: &IosApp, action: &str) -> Value {
    for _ in 0..200 {
        refresh(app);
        thread::sleep(Duration::from_millis(25));
        let contacts = app.event("open", json!({"route": "contacts"}));
        let invites = open_route(app, &contacts, "invites", None);
        if has_action(&invites, action) {
            return invites;
        }
    }
    panic!("timed out waiting for {action} in rendered invites");
}

fn wait_for_contact(app: &IosApp, name: &str) -> Value {
    for _ in 0..200 {
        refresh(app);
        thread::sleep(Duration::from_millis(25));
        let contacts = app.event("open", json!({"route": "contacts"}));
        if let Some(item) = contacts["items"].as_array().and_then(|items| {
            items.iter().find(|item| {
                item["action"] == "open"
                    && item["params"]["route"] == "contact"
                    && item["text"].as_str().unwrap_or("").contains(name)
            })
        }) {
            return app.event("open", item["params"].clone());
        }
    }
    panic!("timed out waiting for contact {name}");
}

fn wait_for_chat_message(app: &IosApp, label: Option<&str>, body: &str) -> Value {
    for _ in 0..200 {
        refresh(app);
        thread::sleep(Duration::from_millis(25));
        let messages = app.event("open", json!({"route": "messages"}));
        let Some(item) = messages["items"].as_array().and_then(|items| {
            items.iter().find(|item| {
                item["action"] == "open"
                    && item["params"]["route"] == "chat"
                    && label
                        .map(|needle| item["text"].as_str().unwrap_or("").contains(needle))
                        .unwrap_or(true)
            })
        }) else {
            continue;
        };
        let chat = app.event("open", item["params"].clone());
        if chat["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["type"] == "message" && item["mine"] == false && item["text"] == body
            })
        }) {
            return chat;
        }
    }
    panic!("timed out waiting for message {body}");
}

fn group_ready(app: &IosApp, label: &str, member: &str) -> Option<Value> {
    let messages = app.event("open", json!({"route": "messages"}));
    let item = messages["items"].as_array()?.iter().find(|item| {
        item["action"] == "open"
            && item["params"]["route"] == "chat"
            && item["text"].as_str().unwrap_or("").contains(label)
    })?;
    let chat_params = item["params"].clone();
    let chat = app.event("open", chat_params.clone());
    let group_button = chat["items"]
        .as_array()?
        .iter()
        .find(|item| item["action"] == "open" && item["params"]["route"] == "group")?;
    let group = app.event("open", group_button["params"].clone());
    let items = group["items"].as_array()?;
    let membership_ready = items.iter().any(|item| {
        item["type"] == "text" && item["text"].as_str().unwrap_or("").contains("成员 2/")
    });
    let member_ready = items
        .iter()
        .any(|item| item["type"] == "text" && item["text"].as_str().unwrap_or("").contains(member));
    if membership_ready && member_ready {
        Some(app.event("open", chat_params))
    } else {
        None
    }
}

fn wait_for_group_ready(owner: &IosApp, peer: &IosApp, label: &str) -> (Value, Value) {
    for _ in 0..200 {
        refresh(owner);
        refresh(peer);
        thread::sleep(Duration::from_millis(25));
        if let (Some(owner_chat), Some(peer_chat)) = (
            group_ready(owner, label, "IosPeer"),
            group_ready(peer, label, "IosOwner"),
        ) {
            return (owner_chat, peer_chat);
        }
    }
    panic!("timed out waiting for both group members");
}

#[test]
fn ios_c_bridge_runs_real_direct_and_group_welcome_over_two_https_relays() {
    let env = DualRelayEnv::start_default();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("host clock before Unix epoch")
        .as_millis() as u64;
    // DualRelayEnv is normally deterministic. This host C-ABI fixture uses the
    // production SystemClock inside weiyi_core_init, so align the real HTTPS
    // relays with the host clock before issuing capabilities.
    env.clock.set_ms(now_ms);
    let owner = IosApp::init(&env, "IosOwner");
    let peer = IosApp::init(&env, "IosPeer");

    // Direct chat: both invitation and send actions are rendered UI events.
    let peer_me = peer.event("open", json!({"route": "me"}));
    let mut peer_invite = open_route(&peer, &peer_me, "my_invite", None);
    if peer_invite["auth"] == true {
        peer_invite = peer.event("auth_ok", json!({}));
    }
    let peer_invite = click(
        &peer,
        &peer_invite,
        "people.contact.invite.create",
        Some("生成邀请"),
        json!({}),
    );
    let invite_code = copy_value(&peer_invite, "邀请口令").expect("peer invite code");

    let owner_contacts = owner.event("open", json!({"route": "contacts"}));
    let owner_add = open_route(&owner, &owner_contacts, "contact_add", None);
    let preview = click(
        &owner,
        &owner_add,
        "people.contact.invite.preview",
        None,
        json!({"invite_code": invite_code}),
    );
    let preview = if preview["auth"] == true {
        owner.event("auth_ok", json!({}))
    } else {
        preview
    };
    click(
        &owner,
        &preview,
        "people.contact.request.send",
        None,
        json!({}),
    );
    settle(&owner);
    let peer_invites = wait_for_invite(&peer, "people.contact.request.accept");
    click(
        &peer,
        &peer_invites,
        "people.contact.request.accept",
        None,
        json!({}),
    );
    refresh(&peer);
    let contact = wait_for_contact(&owner, "IosPeer");
    let chat = open_route(&owner, &contact, "chat", Some("打开聊天"));
    click(
        &owner,
        &chat,
        "chat.send",
        Some("发送"),
        json!({"draft": "ios-c-direct"}),
    );
    settle(&owner);
    owner.event("open", json!({"route": "messages"}));
    let _peer_chat = wait_for_chat_message(&peer, None, "ios-c-direct");

    // Group Welcome: use the rendered group form, then accept through the peer UI.
    let owner_messages = owner.event("open", json!({"route": "messages"}));
    let new_group = open_route(&owner, &owner_messages, "new_group", None);
    let peer_id = new_group["items"]
        .as_array()
        .and_then(|items| {
            items.iter().find_map(|item| {
                item["key"]
                    .as_str()
                    .and_then(|key| key.strip_prefix("invitee:"))
                    .map(str::to_owned)
            })
        })
        .expect("group form must expose the verified peer id");
    let mut group_values = json!({"group_name": "Ios C Group"});
    group_values[format!("invitee:{peer_id}")] = json!(true);
    let group_chat = click(
        &owner,
        &new_group,
        "chat.create_group",
        Some("创建群聊"),
        group_values,
    );
    assert_eq!(group_chat["route"], "chat");
    settle(&owner);
    let peer_invites = wait_for_invite(&peer, "people.group.invite.accept");
    click(
        &peer,
        &peer_invites,
        "people.group.invite.accept",
        Some("接受入群"),
        json!({}),
    );
    let (owner_group, peer_group) = wait_for_group_ready(&owner, &peer, "Ios C Group");
    click(
        &peer,
        &peer_group,
        "chat.send",
        Some("发送"),
        json!({"draft": "ios-c-group-peer"}),
    );
    settle(&peer);
    let _owner_peer_message =
        wait_for_chat_message(&owner, Some("Ios C Group"), "ios-c-group-peer");
    click(
        &owner,
        &owner_group,
        "chat.send",
        Some("发送"),
        json!({"draft": "ios-c-group-owner"}),
    );
    settle(&owner);
    let _peer_group_message =
        wait_for_chat_message(&peer, Some("Ios C Group"), "ios-c-group-owner");
}
