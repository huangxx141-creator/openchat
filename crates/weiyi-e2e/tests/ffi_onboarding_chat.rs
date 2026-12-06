//! Exercise the public app commands, not the Core fixture's upsert/invite shortcuts.
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdout, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use weiyi_core::SqlCipherKey;
use weiyi_e2e::DualRelayEnv;
use weiyi_ffi::mobile::{Backend, State};
use weiyi_relay::{config::RelayConfig, provision};

struct App {
    child: RefCell<Child>,
    replies: RefCell<BufReader<ChildStdout>>,
    launch_config: Value,
}
impl Drop for App {
    fn drop(&mut self) {
        let child = self.child.get_mut();
        drop(child.stdin.take());
        let _ = child.wait();
    }
}
impl App {
    fn cmd(&self, cmd: &str, args: Value) -> Value {
        writeln!(
            self.child.borrow_mut().stdin.as_mut().unwrap(),
            "{}",
            json!({"cmd":cmd,"args":args})
        )
        .unwrap();
        let mut reply = String::new();
        self.replies.borrow_mut().read_line(&mut reply).unwrap();
        let v: Value = serde_json::from_str(&reply).expect("app process returned no JSON");
        assert_eq!(v["ok"], true, "{cmd}: {}", v["error"]);
        v["data"].clone()
    }
    fn launch(cfg: &Value) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_weiyi-app-worker"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut replies = BufReader::new(child.stdout.take().unwrap());
        writeln!(child.stdin.as_mut().unwrap(), "{cfg}").unwrap();
        let mut ready = String::new();
        replies.read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");
        Self {
            child: RefCell::new(child),
            replies: RefCell::new(replies),
            launch_config: cfg.clone(),
        }
    }
    fn fresh(env: &DualRelayEnv, name: &str) -> (Self, Value) {
        let cfg = Self::config(env, name);
        let app = Self::launch(&cfg);
        assert_eq!(app.cmd("list_relays", json!({}))["relays"], json!([]));
        let id = app.cmd("create_identity", json!({"display_name": name}))["identity"].clone();
        let device = id["device_id"].as_str().unwrap();
        let mb = format!("mbx_{}", uuid::Uuid::new_v4().simple());
        let tmp = format!("inv_{}", uuid::Uuid::new_v4().simple());
        for (i, (relay, url, key)) in [
            ("relay-n1-selfhost", &env.n1_url, &env.n1_key),
            ("relay-n2-selfhost", &env.n2_url, &env.n2_key),
        ]
        .into_iter()
        .enumerate()
        {
            let config =
                RelayConfig::for_test_with_key(relay, env.temp_dir.path().into(), key.clone());
            let b = provision::issue(&config, url, device, Some(mb.clone()), Some(tmp.clone()))
                .unwrap();
            app.cmd("upsert_relay", json!({"bundle": b, "priority": i}));
        }
        drop(app);
        (Self::launch(&cfg), id)
    }
    fn config(env: &DualRelayEnv, name: &str) -> Value {
        json!({
            "db_path":env.temp_dir.path().join(format!("{name}.db")),
            "db_key_hex":SqlCipherKey::generate().to_hex(),
            "extra_ca_pem":std::str::from_utf8(&env.tls.cert_pem).unwrap()
        })
    }
    fn contacts(&self) -> Vec<Value> {
        self.cmd("list_contacts", json!({}))["contacts"]
            .as_array()
            .unwrap()
            .clone()
    }
    fn has(&self, conv: &Value, body: &str) -> bool {
        self.cmd("get_messages", json!({"conversation_id":conv}))["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["body"] == body)
    }
}

struct AppBackend<'a> {
    app: &'a App,
}

impl Backend for AppBackend<'_> {
    fn call(&mut self, command: &str, args: Value) -> Result<Value, String> {
        Ok(self.app.cmd(command, args))
    }
}

struct Ui<'a> {
    app: &'a App,
    state: State,
}

impl<'a> Ui<'a> {
    fn new(app: &'a App) -> Self {
        Self {
            app,
            state: State::default(),
        }
    }
    fn event(&mut self, action: &str, values: Value) -> Value {
        let event = json!({"action": action, "values": values});
        let mut backend = AppBackend { app: self.app };
        self.state.step(&mut backend, &event)
    }
    fn start(&mut self) -> Value {
        self.event("start", json!({}))
    }
    fn refresh(&mut self) -> Value {
        self.event("refresh", json!({}))
    }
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
        .unwrap_or_else(|| panic!("missing UI button action={action} text={text:?} in {view}"))
}

fn click(
    ui: &mut Ui<'_>,
    view: &Value,
    action: &str,
    text: Option<&str>,
    mut values: Value,
) -> Value {
    let item = button(view, action, text);
    if let Some(params) = item["params"].as_object() {
        for (key, value) in params {
            values[key] = value.clone();
        }
    }
    ui.event(action, values)
}

fn open_route(ui: &mut Ui<'_>, view: &Value, route: &str, label: Option<&str>) -> Value {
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
        .unwrap_or_else(|| panic!("missing route button {route} in {view}"));
    let mut values = json!({});
    for (key, value) in item["params"].as_object().unwrap() {
        values[key] = value.clone();
    }
    ui.event("open", values)
}

fn invite_peer_to_owner(peer: &mut Ui<'_>, owner: &mut Ui<'_>) {
    let me = peer.event("open", json!({"route":"me"}));
    let my_invite = open_route(peer, &me, "my_invite", None);
    let my_invite = if my_invite["auth"] == true {
        peer.event("auth_ok", json!({}))
    } else {
        my_invite
    };
    let invite = click(
        peer,
        &my_invite,
        "people.contact.invite.create",
        Some("生成邀请"),
        json!({}),
    );
    let invite = if invite["auth"] == true {
        peer.event("auth_ok", json!({}))
    } else {
        invite
    };
    let code = invite["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "copy")
        .unwrap_or_else(|| panic!("invite view has no copy item: {invite}"))["value"]
        .as_str()
        .unwrap()
        .to_owned();

    // Feed an actual, signed two-relay invitation through a camera-like luminance image.
    let bits=weiyi_ffi::mobile::qr::modules(&code).expect("compact two-relay QR");
    let n=bits.len().isqrt();let side=(n+8)*5;
    let mut frame=vec![232;side*side];
    for y in 0..n*5 {for x in 0..n*5 {
        if bits[y/5*n+x/5]!=0 {frame[(y+20)*side+x+20]=24+((x+y)%12) as u8;}
    }}
    let scanned=weiyi_ffi::mobile::qr::read(side,side,&frame).expect("signed QR roundtrip");
    assert_eq!(scanned,code);
    let old=weiyi_ffi::mobile::qr::encode(&code,true).map(|b|b.len().isqrt());
    assert!(old.is_none_or(|v|n<v));
    eprintln!("signed test invite: {} text bytes; compact QR {} modules; legacy {:?}",code.len(),n,old);
    let code=scanned;

    let contacts = owner.event("open", json!({"route":"contacts"}));
    let add = open_route(owner, &contacts, "contact_add", None);
    let preview = click(
        owner,
        &add,
        "people.contact.invite.preview",
        None,
        json!({"invite_code":code}),
    );
    let preview = if preview["auth"] == true {
        owner.event("auth_ok", json!({}))
    } else {
        preview
    };
    click(
        owner,
        &preview,
        "people.contact.request.send",
        None,
        json!({"invite_code":code}),
    );

    owner.refresh();
    peer.refresh();
    let contacts = peer.event("open", json!({"route":"contacts"}));
    let invites = open_route(peer, &contacts, "invites", None);
    let accepted = click(
        peer,
        &invites,
        "people.contact.request.accept",
        None,
        json!({}),
    );
    assert_eq!(accepted["route"], "contacts");
    peer.refresh();
    owner.refresh();
}

fn sync(apps: &[&App]) {
    for app in apps {
        app.cmd("sync_now", json!({}));
    }
}

#[test]
fn three_fresh_ffi_clients_import_node_bundles_then_chat_on_two_https_relays() {
    let mut env = DualRelayEnv::start_default();
    env.clock.set_ms(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
    );
    let (a, _) = App::fresh(&env, "Ada");
    let (b, bid) = App::fresh(&env, "Bo");
    let (c, cid) = App::fresh(&env, "Chen");
    for peer in [&b, &c] {
        let inv = peer.cmd("create_contact_invite", json!({}))["invite"].clone();
        let signed = weiyi_protocol::SignedContactInvite::decode_and_verify_signature(
            inv["invite_code"].as_str().unwrap(),
            false,
        )
        .unwrap();
        let routes = &signed.payload.temp_inbox_routes.payload.relays;
        assert_eq!(routes.len(), 2);
        for r in routes {
            let key = if r.relay_id == "relay-n1-selfhost" {
                &env.n1_key
            } else {
                &env.n2_key
            };
            let ring = weiyi_protocol::CapabilityKeyRing::new(key.clone());
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64;
            let claim = weiyi_protocol::verify_capability_token(
                &r.write_token,
                &ring,
                &r.relay_id,
                now,
                &weiyi_protocol::EmptyRevocationLookup,
            )
            .unwrap();
            assert!(
                matches!(
                    claim.scope,
                    weiyi_protocol::CapabilityScope::Write {
                        grant: weiyi_protocol::WriteGrantKind::TempInvite { .. }
                    }
                ),
                "public invite must never contain a permanent contact write grant"
            );
        }
        let args = json!({"invite_code":inv["invite_code"]});
        assert_eq!(
            a.cmd("preview_contact_invite", args.clone())["status"],
            "valid"
        );
        a.cmd("send_contact_request", args);
        sync(&[&a, peer]);
        let pending = peer.cmd("list_pending_invites", json!({}));
        let received = pending["invites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["raw_kind"] == "contact_incoming")
            .expect("peer did not receive the request");
        peer.cmd(
            "accept_contact_request",
            json!({"invite_id":received["invite_id"]}),
        );
        sync(&[peer, &a]);
        assert_eq!(peer.contacts().len(), 1);
    }
    let direct = a
        .contacts()
        .into_iter()
        .find(|p| p["identity_id"] == bid["identity_id"])
        .unwrap();
    a.cmd(
        "send_text_message",
        json!({"conversation_id":direct["conversation_id"],"body":"ffi-direct"}),
    );
    sync(&[&a, &b]);
    assert!(b.has(&b.contacts()[0]["conversation_id"], "ffi-direct"));
    let group = a.cmd("create_group",json!({"name":"small group","invitee_identity_ids":[bid["identity_id"],cid["identity_id"]]}));
    let gid = &group["conversation"]["group_id"];
    let join = |peer: App| -> App {
        sync(&[&a, &peer]);
        let inv = peer.cmd("list_pending_invites", json!({}))["invites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["group_id"] == *gid && p["kind"] == "group_invite")
            .unwrap()
            .clone();
        peer.cmd(
            "accept_group_invite",
            json!({"invite_id":inv["invite_id"],"group_id":gid}),
        );
        sync(&[&peer]); // Send the acceptance; the owner hasn't processed it yet.
        let cfg = peer.launch_config.clone();
        drop(peer);
        let owner_sync = a.cmd("sync_now", json!({}));
        assert_eq!(owner_sync["group_ops_committed"], 1);
        let restarted = App::launch(&cfg);
        let conversations = || {
            restarted.cmd("list_conversations", json!({}))["conversations"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["group_id"] == *gid)
                .count()
        };
        assert_eq!(
            conversations(),
            0,
            "acceptance alone cannot establish an MLS group"
        );
        sync(&[&restarted]); // Fetch the Welcome queued while this process was stopped.
        assert_eq!(
            conversations(),
            1,
            "the first completed receive must materialize the group"
        );
        restarted
    };
    let b = join(b);
    let c = join(c);
    sync(&[&b, &c, &a]); // Existing members receive the later membership commit.
    env.stop_n1();
    a.cmd(
        "send_text_message",
        json!({"conversation_id":group["conversation"]["conversation_id"],"body":"ffi-group-n2"}),
    );
    sync(&[&a, &b, &c, &a]);
    for peer in [&b, &c] {
        let convs = peer.cmd("list_conversations", json!({}));
        let conv = convs["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["group_id"] == *gid)
            .unwrap();
        assert!(peer.has(&conv["conversation_id"], "ffi-group-n2"));
    }
}

#[test]
fn rust_mobile_view_actions_drive_onboarding_direct_and_group_welcome_chat() {
    let env = DualRelayEnv::start_default();
    env.clock.set_ms(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
    );

    // First exercise the actual onboarding view, including its editable key and action.
    let onboarding = App::launch(&App::config(&env, "UiOnboarding"));
    let mut onboarding_ui = Ui::new(&onboarding);
    let onboarding_view = onboarding_ui.start();
    assert_eq!(onboarding_view["route"], "onboarding");
    assert!(
        onboarding_view["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| { item["type"] == "input" && item["key"] == "display_name" })
    );
    let identity_view = click(
        &mut onboarding_ui,
        &onboarding_view,
        "people.identity.create",
        Some("创建身份"),
        json!({"display_name":"UI Onboarding"}),
    );
    assert_ne!(identity_view["route"], "onboarding");
    drop(onboarding_ui);
    drop(onboarding);

    // All subsequent mutations go through State::step and a Backend adapter;
    // App::cmd is only the transport/database boundary used by that adapter.
    let (a, _) = App::fresh(&env, "UiAda");
    let (mut b, bid) = App::fresh(&env, "UiBo");
    let (mut c, cid) = App::fresh(&env, "UiChen");
    let mut ua = Ui::new(&a);
    let mut ub = Ui::new(&b);
    let mut uc = Ui::new(&c);
    assert_eq!(ua.start()["route"], "messages");
    assert_eq!(ub.start()["route"], "messages");
    assert_eq!(uc.start()["route"], "messages");

    invite_peer_to_owner(&mut ub, &mut ua);
    invite_peer_to_owner(&mut uc, &mut ua);

    // Open the direct chat via the visible contact and chat buttons, then send
    // by the rendered `chat.send` action rather than calling the core command.
    let contacts = ua.event("open", json!({"route":"contacts"}));
    let bo_contact = open_route(&mut ua, &contacts, "contact", Some("UiBo"));
    let bo_chat = open_route(&mut ua, &bo_contact, "chat", Some("打开聊天"));
    let direct_view = click(
        &mut ua,
        &bo_chat,
        "chat.send",
        Some("发送"),
        json!({"draft":"ui-direct-message"}),
    );
    assert!(direct_view.to_string().contains("消息已提交"));
    // Leave the chat before syncing: this keeps the UI rendering on the list
    // view while the delivery worker materializes the outgoing event.
    ua.event("open", json!({"route":"messages"}));
    ua.refresh();
    ub.refresh();
    let b_messages = ub.event("open", json!({"route":"messages"}));
    let b_chat = open_route(&mut ub, &b_messages, "chat", None);
    assert!(b_chat.to_string().contains("ui-direct-message"));

    // Create the group using only the rendered name input, member checkboxes,
    // and the visible create button.
    let messages = ua.event("open", json!({"route":"messages"}));
    let new_group = open_route(&mut ua, &messages, "new_group", None);
    let mut group_values = json!({"group_name":"UI Welcome Group"});
    group_values[format!("invitee:{}", bid["identity_id"].as_str().unwrap())] = json!(true);
    group_values[format!("invitee:{}", cid["identity_id"].as_str().unwrap())] = json!(true);
    let group_chat = click(
        &mut ua,
        &new_group,
        "chat.create_group",
        Some("创建群聊"),
        group_values,
    );
    assert_eq!(group_chat["route"], "chat");
    let group_conversation_id = group_chat["id"].as_str().unwrap().to_owned();
    let group_id=a.cmd("get_conversation",json!({"conversation_id":group_conversation_id}))["conversation"]["group_id"].clone();
    assert!(group_id.is_string());
    let group_detail = open_route(&mut ua, &group_chat, "group", Some("查看群详情"));
    assert!(group_detail.to_string().contains("UI Welcome Group"));
    // A Rust UI foreground tick posts the two invitations. Both invitees must
    // pull their own mailboxes before either has a visible Accept button.
    ua.refresh();
    ub.refresh();
    uc.refresh();

    // B accepts first. The owner processes that acceptance, then B is
    // restarted before its first Welcome is fetched, matching the real MLS
    // boundary rather than treating acceptance as group establishment.
    let b_contacts = ub.event("open", json!({"route":"contacts"}));
    let b_invites = open_route(&mut ub, &b_contacts, "invites", None);
    click(
        &mut ub,
        &b_invites,
        "people.group.invite.accept",
        Some("接受入群"),
        json!({}),
    );
    ub.refresh();
    ua.refresh();

    let b_cfg = b.launch_config.clone();
    drop(ub);
    drop(b);
    b = App::launch(&b_cfg);
    let mut ub = Ui::new(&b);
    ub.start();
    let b_welcome_messages = ub.refresh();
    let b_group_chat = open_route(&mut ub, &b_welcome_messages, "chat", Some("群聊"));
    let b_conv=b_group_chat["id"].clone();
    assert_eq!(b.cmd("get_conversation",json!({"conversation_id":b_conv}))["conversation"]["group_id"],group_id);
    assert!(button(&b_group_chat, "chat.send", Some("发送"))["type"] == "button");

    // C accepts separately; the owner commits the second membership change,
    // then C restarts and fetches its own first Welcome.
    let c_contacts = uc.event("open", json!({"route":"contacts"}));
    let c_invites = open_route(&mut uc, &c_contacts, "invites", None);
    click(
        &mut uc,
        &c_invites,
        "people.group.invite.accept",
        Some("接受入群"),
        json!({}),
    );
    uc.refresh();
    ua.refresh();
    ub.refresh();

    let c_cfg = c.launch_config.clone();
    drop(uc);
    drop(c);
    c = App::launch(&c_cfg);
    let mut uc = Ui::new(&c);
    uc.start();
    let c_welcome_messages = uc.refresh();
    let c_group_chat = open_route(&mut uc, &c_welcome_messages, "chat", Some("群聊"));
    let c_conv=c_group_chat["id"].clone();
    assert_eq!(c.cmd("get_conversation",json!({"conversation_id":c_conv}))["conversation"]["group_id"],group_id);

    // Finally send from the owner through the rendered group chat and verify
    // that both Welcome recipients can discover and decrypt the message.
    let owner_group_chat = ua.event("open", json!({"route":"chat", "id":group_conversation_id}));
    click(
        &mut ua,
        &owner_group_chat,
        "chat.send",
        Some("发送"),
        json!({"draft":"ui-group-message"}),
    );
    ua.refresh();
    ub.refresh();
    uc.refresh();
    let b_group = ub.event("open", json!({"route":"chat", "id":b_conv}));
    let c_group = uc.event("open", json!({"route":"chat", "id":c_conv}));
    assert!(b_group.to_string().contains("ui-group-message"));
    assert!(c_group.to_string().contains("ui-group-message"));
}

fn raw_app_cmd(app: &App, cmd: &str, args: Value) -> Value {
    writeln!(
        app.child.borrow_mut().stdin.as_mut().unwrap(),
        "{}",
        json!({"cmd":cmd,"args":args})
    )
    .unwrap();
    let mut reply = String::new();
    app.replies.borrow_mut().read_line(&mut reply).unwrap();
    serde_json::from_str(&reply).expect("app process returned no JSON")
}

#[test]
fn ffi_invite_quota_renews_with_same_device_and_permanent_mailbox() {
    // This is an offline-only fixture: two ephemeral localhost HTTPS relays,
    // a temporary directory, and bundles signed by the fixture relay keys.
    let env = DualRelayEnv::start_default();
    env.clock.set_ms(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64,
    );
    let cfg = App::config(&env, "InviteRenewal");
    let app = App::launch(&cfg);
    let identity =
        app.cmd("create_identity", json!({"display_name":"Invite Renewal"}))["identity"].clone();
    let device_id = identity["device_id"].as_str().unwrap().to_owned();
    let permanent_mailbox = format!("mbx_{}", uuid::Uuid::new_v4().simple());
    let mut old_bundles = Vec::new();
    for (priority, (relay, url, key)) in [
        ("relay-n1-selfhost", &env.n1_url, &env.n1_key),
        ("relay-n2-selfhost", &env.n2_url, &env.n2_key),
    ]
    .into_iter()
    .enumerate()
    {
        let bundle = provision::issue(
            &RelayConfig::for_test_with_key(relay, env.temp_dir.path().into(), key.clone()),
            url,
            &device_id,
            Some(permanent_mailbox.clone()),
            Some(format!(
                "inv_old_{priority}_{}",
                uuid::Uuid::new_v4().simple()
            )),
        )
        .unwrap();
        let raw = serde_json::to_value(&bundle).unwrap();
        assert_eq!(raw["device_id"], device_id);
        assert_eq!(raw["mailbox_handle"], permanent_mailbox);
        app.cmd("upsert_relay", json!({"bundle":raw, "priority":priority}));
        old_bundles.push(raw);
    }

    let before = app.cmd("list_relays", json!({}))["relays"].clone();
    assert_eq!(before.as_array().unwrap().len(), 2);
    assert!(
        before
            .as_array()
            .unwrap()
            .iter()
            .all(|relay| relay["mailbox_handle"] == permanent_mailbox)
    );

    let mut old_temp_mailboxes = Vec::new();
    for index in 0..8 {
        let invite = app.cmd("create_contact_invite", json!({"ttl_secs":1800}))["invite"].clone();
        assert!(!invite["invite_code"].as_str().unwrap().is_empty());
        let signed = weiyi_protocol::SignedContactInvite::decode_and_verify_signature(
            invite["invite_code"].as_str().unwrap(),
            false,
        )
        .unwrap();
        let routes = &signed.payload.temp_inbox_routes.payload.relays;
        assert_eq!(
            routes.len(),
            2,
            "invite {index} must retain both fixture relays"
        );
        for route in routes {
            assert_ne!(route.mailbox_handle, permanent_mailbox);
            old_temp_mailboxes.push(route.mailbox_handle.clone());
        }
    }
    assert_eq!(old_temp_mailboxes.len(), 16);

    let exhausted = raw_app_cmd(&app, "create_contact_invite", json!({"ttl_secs":1800}));
    assert_eq!(exhausted["ok"], false);
    assert!(
        exhausted["error"].to_string().contains("名额")
            || exhausted["error"].to_string().contains("用完"),
        "the ninth invite must report quota exhaustion: {exhausted}"
    );

    // Re-importing the exact old signed bundle must not resurrect spent grants.
    for (priority, raw) in old_bundles.iter().enumerate() {
        app.cmd("upsert_relay", json!({"bundle":raw, "priority":priority}));
    }
    let still_exhausted = raw_app_cmd(&app, "create_contact_invite", json!({"ttl_secs":1800}));
    assert_eq!(still_exhausted["ok"], false);

    // The operator signs a fresh bundle for the same device and the same
    // permanent mailbox; only the temporary invite grant set is replaced.
    for (priority, (relay, url, key)) in [
        ("relay-n1-selfhost", &env.n1_url, &env.n1_key),
        ("relay-n2-selfhost", &env.n2_url, &env.n2_key),
    ]
    .into_iter()
    .enumerate()
    {
        let bundle = provision::issue(
            &RelayConfig::for_test_with_key(relay, env.temp_dir.path().into(), key.clone()),
            url,
            &device_id,
            Some(permanent_mailbox.clone()),
            Some(format!(
                "inv_new_{priority}_{}",
                uuid::Uuid::new_v4().simple()
            )),
        )
        .unwrap();
        assert_eq!(bundle.device_id, device_id);
        assert_eq!(bundle.mailbox_handle, permanent_mailbox);
        app.cmd(
            "upsert_relay",
            json!({"bundle":serde_json::to_value(bundle).unwrap(), "priority":priority}),
        );
    }

    let after = app.cmd("list_relays", json!({}))["relays"].clone();
    assert_eq!(after.as_array().unwrap().len(), 2);
    assert!(after
        .as_array()
        .unwrap()
        .iter()
        .all(|relay| relay["mailbox_handle"] == permanent_mailbox));

    let renewed = app.cmd("create_contact_invite", json!({"ttl_secs":1800}))["invite"].clone();
    let renewed_signed = weiyi_protocol::SignedContactInvite::decode_and_verify_signature(
        renewed["invite_code"].as_str().unwrap(),
        false,
    )
    .unwrap();
    assert!(renewed_signed
        .payload
        .temp_inbox_routes
        .payload
        .relays
        .iter()
        .all(|route| !old_temp_mailboxes.contains(&route.mailbox_handle)));
}
