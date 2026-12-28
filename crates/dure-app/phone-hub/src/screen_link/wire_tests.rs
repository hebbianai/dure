//! The JSON each message is. An app and a backend of different builds speak
//! it, so a change here is a change of the protocol.

use super::*;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::fmt::Debug;

#[track_caller]
fn is<T: Serialize + DeserializeOwned + PartialEq + Debug>(message: T, expected: Value) {
    assert_eq!(serde_json::to_value(&message).unwrap(), expected);
    assert_eq!(serde_json::from_value::<T>(expected).unwrap(), message);
}

#[test]
fn a_stream_says_what_it_is() {
    is(
        StreamHello {
            screen_link_version: 1,
            stream: Stream::Control {
                channel: "stable".into(),
                generation: "g-1".into(),
                serves: vec!["git-status".into(), REMOTE_ATTACH.into()],
            },
        },
        json!({
            "screen_link_version": 1, "stream": "control", "channel": "stable",
            "generation": "g-1", "serves": ["git-status", "remote-attach"],
        }),
    );
    is(
        StreamHello {
            screen_link_version: 1,
            stream: Stream::Request {
                attach_id: "a-1".into(),
                stream_id: "s-1".into(),
            },
        },
        json!({
            "screen_link_version": 1, "stream": "request", "attach_id": "a-1", "stream_id": "s-1",
        }),
    );
}

#[test]
fn the_hub_greets_or_refuses() {
    is(
        Greeting::Welcome {
            screen_link_version: 1,
            attach_id: "a-1".into(),
        },
        json!({ "type": "welcome", "screen_link_version": 1, "attach_id": "a-1" }),
    );
    for (code, name) in [
        (Refusal::GenerationMismatch, "generation_mismatch"),
        (Refusal::NotOwner, "not_owner"),
        (Refusal::NotHosting, "not_hosting"),
        (Refusal::VersionUnsupported, "version_unsupported"),
    ] {
        is(
            Greeting::Refused { code },
            json!({ "type": "refused", "code": name }),
        );
    }
}

#[test]
fn the_screen_publishes() {
    is(
        FromScreen::Layout {
            layout: SidebarLayout {
                desktop_order: vec!["Workspace".into()],
                ..Default::default()
            },
            box_access: Vec::new(),
        },
        json!({
            "type": "layout",
            "layout": {
                "placements": {}, "desktop_order": ["Workspace"], "remote_hosts": [],
                "chat_agents": [],
            },
        }),
    );
    let reached = json!([
        {
            "id": "box-1", "auth": "key", "host": "box.example", "port": 22, "user": "dev",
            "key_path": null, "ssh_config_alias": null, "known_hosts_name": null,
            "route_digest": null,
        },
        { "id": "box-2", "auth": "password" },
    ]);
    is(
        FromScreen::Layout {
            layout: SidebarLayout::default(),
            box_access: serde_json::from_value(reached.clone()).unwrap(),
        },
        json!({
            "type": "layout",
            "layout": {
                "placements": {}, "desktop_order": [], "remote_hosts": [], "chat_agents": [],
            },
            "box_access": reached,
        }),
    );
    let offer = HubLaunchOffer::unpublished();
    is(
        FromScreen::LaunchOffer {
            offer: offer.clone(),
        },
        json!({ "type": "launch_offer", "offer": offer }),
    );
    is(
        FromScreen::listed("r-1".into(), Ok(Vec::new().into())),
        json!({ "type": "remote_rows", "id": "r-1", "rows": [] }),
    );
    is(
        FromScreen::listed("r-1".into(), Err("unreachable".into())),
        json!({ "type": "remote_rows", "id": "r-1", "detail": "unreachable" }),
    );
    is(
        FromScreen::listed(
            "r-1".into(),
            Ok(ListedBox {
                rows: Vec::new(),
                account: Some(account()),
            }),
        ),
        json!({
            "type": "remote_rows", "id": "r-1", "rows": [],
            "account": { "user": "dev", "host_key_fingerprints": [account().host_key_fingerprints[0]] },
        }),
    );
    is(
        FromScreen::AlertRules {
            rules: AlertRules {
                agent_messages: true,
            },
        },
        json!({
            "type": "alert_rules",
            "rules": { "agent_messages": true },
        }),
    );
    // An older screen's rule for the finished turns of managed agents is
    // taken and left (#3124).
    assert_eq!(
        serde_json::from_value::<FromScreen>(json!({
            "type": "alert_rules",
            "rules": { "managed_agent_done": true, "agent_messages": true },
        }))
        .unwrap(),
        FromScreen::AlertRules {
            rules: AlertRules {
                agent_messages: true,
            },
        }
    );
    // A rule the screen does not name is off.
    assert_eq!(
        serde_json::from_value::<FromScreen>(json!({ "type": "alert_rules", "rules": {} }))
            .unwrap(),
        FromScreen::AlertRules {
            rules: AlertRules::default()
        }
    );
}

fn account() -> HostMachine {
    HostMachine {
        user: "dev".into(),
        host_key_fingerprints: vec![dure_hub_protocol::fingerprint::of_der(b"a host key")],
    }
}

/// The account a box was read as crosses with its rows and is read back
/// with them; a hub before it reads the rows alone, and a screen before it
/// names none (#2247).
#[test]
fn a_box_s_account_crosses_with_its_rows_and_older_peers_read_on() {
    /// `FromScreen::RemoteRows` as a hub before the account has it.
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Before {
        RemoteRows {
            id: String,
            #[serde(flatten)]
            rows: RemoteRows,
        },
    }
    let listed = ListedBox {
        rows: Vec::new(),
        account: Some(account()),
    };
    let newer = FromScreen::listed("r-1".into(), Ok(listed.clone()));
    let framed = frame::encode(&newer, MAX_CONTROL_BYTES).unwrap();
    let bytes = frame::read_bytes(&mut framed.as_slice(), MAX_CONTROL_BYTES).unwrap();
    let Before::RemoteRows { id, rows } = serde_json::from_slice::<Before>(&bytes).unwrap();
    assert_eq!((id.as_str(), rows), ("r-1", RemoteRows::Rows(Vec::new())));

    let FromScreen::RemoteRows { rows, account, .. } = serde_json::from_slice(&bytes).unwrap()
    else {
        panic!("the rows of a box");
    };
    assert_eq!(rows.read_as(account), Ok(listed));
    let older = json!({ "type": "remote_rows", "id": "r-1", "rows": [] });
    let FromScreen::RemoteRows { rows, account, .. } = serde_json::from_value(older).unwrap()
    else {
        panic!("the rows of a box");
    };
    assert_eq!(rows.read_as(account), Ok(Vec::new().into()));
}

/// A hub before the alert rules reads them as a message it does not know.
#[test]
fn a_hub_before_the_alert_rules_reads_them_as_unknown() {
    /// `FromScreen` as that hub has it.
    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    #[allow(dead_code)]
    enum Before {
        Layout {
            layout: SidebarLayout,
        },
        LaunchOffer {
            offer: HubLaunchOffer,
        },
        RemoteRows {
            id: String,
            #[serde(flatten)]
            rows: RemoteRows,
        },
        #[serde(other)]
        Unknown,
    }
    let rules = FromScreen::AlertRules {
        rules: AlertRules {
            agent_messages: true,
        },
    };
    let framed = frame::encode(&rules, MAX_CONTROL_BYTES).unwrap();
    let bytes = frame::read_bytes(&mut framed.as_slice(), MAX_CONTROL_BYTES).unwrap();
    assert!(matches!(
        serde_json::from_slice::<Before>(&bytes).unwrap(),
        Before::Unknown
    ));
}

#[test]
fn the_hub_tells_the_screen() {
    is(
        ToScreen::TerminalWidths {
            snapshot: Snapshot {
                generation: "w-1".into(),
                revision: "3".into(),
                observations: Vec::new(),
            },
        },
        json!({
            "type": "terminal_widths",
            "snapshot": { "generation": "w-1", "revision": "3", "observations": [] },
        }),
    );
    is(
        ToScreen::RemoteRowsAsk {
            id: "r-1".into(),
            host_id: "host-1".into(),
            within_ms: 15_000,
        },
        json!({ "type": "remote_rows_ask", "id": "r-1", "host_id": "host-1", "within_ms": 15_000 }),
    );
    is(
        ToScreen::Open {
            stream_id: "s-1".into(),
            serves: "git-status".into(),
        },
        json!({ "type": "open", "stream_id": "s-1", "serves": "git-status" }),
    );
    for (reason, name) in [
        (Detached::Replaced, "replaced"),
        (Detached::Closing, "closing"),
    ] {
        is(
            ToScreen::Detached { reason },
            json!({ "type": "detached", "reason": name }),
        );
    }
}

#[test]
fn a_chat_read_can_ask_the_screen_for_selection() {
    let asked = json!({
        "profile_id": "remote", "operation": "agent_conversation.read",
        "body": { "limit": 128 }, "within_ms": 8_000, "selection": true,
    });
    let request: ChatRequest = serde_json::from_value(asked.clone()).unwrap();
    assert_eq!(json!(request), asked);
}

#[test]
fn a_request_stream_carries_one_question() {
    is(
        RoundTripRequest {
            answer_within_ms: 15_750,
            request: json!({ "session_id": "s" }),
        },
        json!({ "answer_within_ms": 15_750, "request": { "session_id": "s" } }),
    );
    is(
        RemoteAttachRequest {
            host_id: "host-1".into(),
            writable: true,
            within_ms: 14_000,
        },
        json!({ "host_id": "host-1", "writable": true, "within_ms": 14_000 }),
    );
    is(RemoteAttachAnswer::Opened, json!({ "type": "opened" }));
    is(
        RemoteAttachAnswer::Refused {
            detail: "no key".into(),
            code: None,
        },
        json!({ "type": "refused", "detail": "no key" }),
    );
    is(
        ChatRequest {
            profile_id: "remote".into(),
            operation: "agent_conversation.read".into(),
            body: json!({ "limit": 1 }),
            within_ms: 9_000,
            input_origin: None,
            selection: false,
        },
        json!({
            "profile_id": "remote", "operation": "agent_conversation.read",
            "body": { "limit": 1 }, "within_ms": 9_000,
        }),
    );
    is(
        ChatWatchRequest {
            profile_id: "remote".into(),
            body: json!({}),
            within_ms: 9_000,
        },
        json!({ "profile_id": "remote", "body": {}, "within_ms": 9_000 }),
    );
    is(
        ChatAnswer::Result {
            result: Value::Null,
        },
        json!({ "type": "result", "result": null }),
    );
    is(
        ChatAnswer::Failed {
            code: "recovering".into(),
            message: "later".into(),
        },
        json!({ "type": "failed", "code": "recovering", "message": "later" }),
    );
    is(ChatChanged {}, json!({ "type": "changed" }));
}

/// An optional code never costs the hub the rest of a refusal. A code it
/// doesn't understand is absent when it writes the answer again.
#[test]
fn remote_attach_keeps_known_codes_and_ignores_future_ones() {
    for (suffix, expected) in [
        (r#","code":"other_host_key""#, r#","code":"other_host_key""#),
        ("", ""),
        (r#","code":"later""#, ""),
        (r#","code":{"future":1}"#, ""),
        (r#","code":{"password":null}"#, ""),
    ] {
        let refusal = |extra: &str| {
            let body = format!(r#"{{"type":"refused","detail":"old"{extra}}}"#);
            frame::encode_bytes(body.as_bytes(), MAX_REQUEST_BYTES).unwrap()
        };
        let answer: RemoteAttachAnswer =
            frame::read(&mut refusal(suffix).as_slice(), MAX_REQUEST_BYTES).unwrap();
        assert_eq!(
            frame::encode(&answer, MAX_REQUEST_BYTES).unwrap(),
            refusal(expected)
        );
    }
}

/// The person's mark on a phone's message rides only a chat request (#2239).
/// An older screen reads the frame without it, and a frame without it is
/// unmarked. The link's other requests ignore it, and a mark this build
/// doesn't know reads as none: the message still arrives, unmarked.
#[test]
fn only_a_chat_request_carries_the_persons_mark() {
    let marked = json!({
        "profile_id": "remote", "operation": "agent_conversation.start_turn",
        "body": {}, "within_ms": 9_000, "input_origin": "person",
    });
    is(
        ChatRequest {
            profile_id: "remote".into(),
            operation: "agent_conversation.start_turn".into(),
            body: json!({}),
            within_ms: 9_000,
            input_origin: Some(dure_app::AgentInputOriginV1::Person),
            selection: false,
        },
        marked.clone(),
    );
    /// `ChatRequest` as a screen before the mark has it.
    #[derive(Debug, PartialEq, Deserialize)]
    struct OlderChatRequest {
        profile_id: String,
        operation: String,
        body: Value,
        within_ms: u64,
    }
    let older: OlderChatRequest = serde_json::from_value(marked.clone()).unwrap();
    assert_eq!(older.operation, "agent_conversation.start_turn");
    let mut unknown = marked;
    unknown["input_origin"] = json!("later");
    let read: ChatRequest = serde_json::from_value(unknown).unwrap();
    assert_eq!(read.input_origin, None);
    assert_eq!(read.operation, "agent_conversation.start_turn");

    let with_mark = |mut frame: Value| {
        frame["input_origin"] = json!("person");
        frame
    };
    let watch = ChatWatchRequest {
        profile_id: "remote".into(),
        body: json!({}),
        within_ms: 9_000,
    };
    let read: ChatWatchRequest =
        serde_json::from_value(with_mark(serde_json::to_value(&watch).unwrap())).unwrap();
    assert_eq!(read, watch);
    let attach = RemoteAttachRequest {
        host_id: "host-1".into(),
        writable: true,
        within_ms: 14_000,
    };
    let read: RemoteAttachRequest =
        serde_json::from_value(with_mark(serde_json::to_value(&attach).unwrap())).unwrap();
    assert_eq!(read, attach);
}

/// A later peer's message, refusal or reason is read as one this build does
/// not know, with whatever fields it has, and never ends the stream.
#[test]
fn what_a_later_peer_says_is_read_as_unknown() {
    let later = json!({ "type": "later", "field": { "deep": [1] } });
    assert_eq!(
        serde_json::from_value::<FromScreen>(later.clone()).unwrap(),
        FromScreen::Unknown
    );
    assert_eq!(
        serde_json::from_value::<ToScreen>(later).unwrap(),
        ToScreen::Unknown
    );
    assert_eq!(
        serde_json::from_value::<Greeting>(json!({ "type": "refused", "code": "later" })).unwrap(),
        Greeting::Refused {
            code: Refusal::Unknown
        }
    );
    assert_eq!(
        serde_json::from_value::<ToScreen>(json!({ "type": "detached", "reason": "later" }))
            .unwrap(),
        ToScreen::Detached {
            reason: Detached::Unknown
        }
    );
}

/// Another version is told apart from a broken hello even when the rest of it
/// means something else there.
#[test]
fn a_hello_of_another_version_names_its_version() {
    let stream = Stream::Request {
        attach_id: "a-1".into(),
        stream_id: "s-1".into(),
    };
    let framed = encode_hello(stream.clone()).unwrap();
    assert_eq!(read_hello(&mut framed.as_slice()), Ok(stream));

    let later = json!({ "screen_link_version": 2, "stream": { "kind": "control" } });
    let framed = frame::encode(&later, MAX_HELLO_BYTES).unwrap();
    assert_eq!(
        read_hello(&mut framed.as_slice()),
        Err(HelloError::UnsupportedVersion(2))
    );
    let broken = frame::encode(&json!({ "stream": "control" }), MAX_HELLO_BYTES).unwrap();
    assert!(matches!(
        read_hello(&mut broken.as_slice()),
        Err(HelloError::Frame(_))
    ));
}

/// The asks a screen publishes are a control message an older hub reads as
/// one it doesn't know, through a stand-in with the older type's serde
/// attributes; this hub reads them back whole.
#[test]
fn an_older_hub_reads_the_key_asks_as_an_unknown_message() {
    #[derive(Debug, serde::Deserialize, PartialEq)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum OlderFromScreen {
        LaunchOffer {
            offer: serde_json::Value,
        },
        #[serde(other)]
        Unknown,
    }
    let ask: dure_hub_protocol::ssh_key_ask::HubSshKeyAsk =
        serde_json::from_value(serde_json::json!({
            "host_id": "host-1", "name": "db", "key_type": "ssh-ed25519",
            "fingerprint": "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A",
            "since": "2026-12-15T03:01:00Z", "plain": true,
        }))
        .unwrap();
    let message = FromScreen::SshKeyAsks { asks: vec![ask] };
    let written = serde_json::to_value(&message).unwrap();
    let older: OlderFromScreen = serde_json::from_value(written.clone()).unwrap();
    assert_eq!(older, OlderFromScreen::Unknown);
    assert_eq!(
        serde_json::from_value::<FromScreen>(written).unwrap(),
        message
    );
}

/// A box this hub can't read leaves the sidebar and the other boxes as told.
#[test]
fn a_layout_is_read_without_a_box_this_hub_cannot_read() {
    let message = json!({
        "type": "layout",
        "layout": { "placements": {}, "desktop_order": ["Workspace"] },
        "box_access": [
            { "id": "later", "auth": "certificate" },
            { "id": "vault", "auth": "password" },
        ],
    });
    let FromScreen::Layout { layout, box_access } = serde_json::from_value(message).unwrap() else {
        panic!("a layout");
    };
    assert_eq!(layout.desktop_order, ["Workspace"]);
    assert_eq!(
        serde_json::to_value(box_access).unwrap(),
        json!([{ "id": "vault", "auth": "password" }])
    );
}
