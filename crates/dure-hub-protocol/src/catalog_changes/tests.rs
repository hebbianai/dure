use super::*;
use crate::catalog::{self, CatalogLayout};
use serde_json::json;

fn list(ids: &[u32]) -> HubCatalog {
    serde_json::from_value(json!({
        "hub_catalog_version": crate::HUB_CATALOG_VERSION,
        "now_unix_ms": 1,
        "unreachable": [],
        "sessions": [],
        "chat_sessions": ids.iter().map(|id| json!({
            "box_id":"box", "box_label":"Laptop", "agent_id":id.to_string(), "provider_id":"codex"
        })).collect::<Vec<_>>(),
        "layout": {"placements":{}, "desktop_order":["one"]}
    }))
    .unwrap()
}

fn known(reply: &mut HubCatalog) -> &mut Changes {
    match reply.changes.as_mut() {
        Some(Received::Known(changes)) => changes,
        other => panic!("expected changes, not {other:?}"),
    }
}

fn deliver(reply: &HubCatalog, base: Option<&HeldCatalog>) -> HeldCatalog {
    let bytes = catalog::encode(reply).unwrap();
    assemble(catalog::read(&mut bytes.as_slice()).unwrap(), base).unwrap()
}

#[test]
fn server_key_and_hosts_change_independently_in_both_directions() {
    let mut current = json!(list(&[1]));
    let (whole, mut snapshot) = answer(&list(&[1]), Mark("a".into()), None).unwrap();
    let mut held = deliver(&whole, None);
    let hosts = json!([{"id":"dev","name":"Dev","host":"dev.example","user":"me","port":22,"installed":true}]);
    for (mark, ask, rows) in [
        ("b", true, None),
        ("c", true, Some(hosts.clone())),
        ("d", false, Some(hosts)),
        ("e", false, Some(json!([]))),
        ("f", false, None),
    ] {
        let fields = current.as_object_mut().unwrap();
        fields.remove("needs_server_key");
        fields.remove("direct_hosts");
        if ask {
            fields.insert("needs_server_key".into(), json!(true));
        }
        if let Some(rows) = rows {
            fields.insert("direct_hosts".into(), rows);
        }
        let list = serde_json::from_value(current.clone()).unwrap();
        let (delta, next) = answer(&list, Mark(mark.into()), Some(&snapshot)).unwrap();
        held = deliver(&delta, Some(&held));
        assert_eq!(json!(held.catalog), current);
        snapshot = next;
    }
}

#[test]
fn removed_added_moved_and_cleared_parts_survive_the_wire() {
    let mut old = list(&[1, 2, 3]);
    old.held_hosts = true;
    let (whole, snapshot) = answer(&old, Mark("a".into()), None).unwrap();
    let held = deliver(&whole, None);
    assert_eq!(held.catalog, old);
    let mut current = list(&[3, 4, 1]);
    current.layout = None;
    let (mut delta, next) = answer(&current, Mark("b".into()), Some(&snapshot)).unwrap();
    assert_eq!(delta.chat_sessions.len(), 1);
    let changes = known(&mut delta);
    assert_eq!(changes.removed.len(), 1);
    assert!(changes.order.is_some());
    let held = deliver(&delta, Some(&held));
    assert!(held.layout_changed);
    assert_eq!(held.catalog, current);
    current.now_unix_ms = Some(2);
    let (same, _) = answer(&current, Mark("c".into()), Some(&next)).unwrap();
    assert!(same.chat_sessions.is_empty());
    let held = deliver(&same, Some(&held));
    assert!(!held.layout_changed);
    assert_eq!(held.catalog, current);
    let older = deliver(&old, Some(&held));
    assert_eq!(older.catalog, old);
    assert!(older.mark().is_none());
}

#[test]
fn duplicate_keys_preclude_a_mark_and_boxes_distinguish_rows() {
    let mut duplicate = list(&[1, 1]);
    assert!(answer(&duplicate, Mark("a".into()), None).is_none());
    duplicate.chat_sessions[1].box_id = "other".into();
    assert!(answer(&duplicate, Mark("b".into()), None).is_some());
}

#[test]
fn unknown_row_fields_drop_only_on_the_phone() {
    let old = list(&[1]);
    let (whole, mut snapshot) = answer(&old, Mark("a".into()), None).unwrap();
    let mut wire = json!(whole);
    wire["chat_sessions"][0]["future_field"] = json!("visible to the computer");
    snapshot.rows[0].1 = hash(&wire["chat_sessions"][0]);
    wire["changes"]["row_hashes"][0] = json!(snapshot.rows[0].1);
    wire["changes"]["check"] = json!(snapshot.check());
    let held = assemble(serde_json::from_value(wire).unwrap(), None).unwrap();
    assert_eq!(held.catalog, old);
    let mut next = old.clone();
    next.now_unix_ms = Some(2);
    // A newer computer still sees exactly that row and hash.
    let (mut same, _) = answer(&next, Mark("b".into()), Some(&snapshot)).unwrap();
    same.chat_sessions.clear();
    let changes = known(&mut same);
    changes.row_hashes.clear();
    changes.check = snapshot.check();
    assert_eq!(deliver(&same, Some(&held)).catalog, next);
}

#[test]
fn the_base_and_every_hash_must_match() {
    let old = list(&[1, 2]);
    let (whole, snapshot) = answer(&old, Mark("a".into()), None).unwrap();
    let held = deliver(&whole, None);
    let mut current = old.clone();
    current.chat_sessions[0].display_title = Some("Updated".into());
    let (delta, _) = answer(&current, Mark("b".into()), Some(&snapshot)).unwrap();
    assert_eq!(deliver(&delta, Some(&held)).catalog, current);
    assert!(assemble(delta.clone(), None).is_none());
    for field in ["base", "check", "row_hashes", "layout", "rest"] {
        let mut wire = json!(delta);
        wire["changes"][field] = match field {
            "row_hashes" => json!(["wrong"]),
            "layout" | "rest" => json!({"changed":"wrong"}),
            _ => json!("wrong"),
        };
        assert!(assemble(serde_json::from_value(wire).unwrap(), Some(&held)).is_none());
    }
}

#[test]
fn fixed_seed_changes_always_reconstruct_the_complete_list() {
    let mut seed = 5590_u32;
    let mut draw = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 16
    };
    let (mut computer, mut phone) = (None, None);
    for step in 1..=300 {
        let mut ids: Vec<_> = (0..12).filter(|_| draw() % 4 != 0).collect();
        if draw() % 2 == 0 {
            ids.reverse();
        }
        let mut current = list(&ids);
        current.now_unix_ms = Some(step);
        current.layout = match draw() % 3 {
            0 => None,
            1 => Some(CatalogLayout::default()),
            _ => current.layout,
        };
        current.push_registration = (draw() % 2 == 0).then_some(2);
        for row in &mut current.chat_sessions {
            if draw() % 4 == 0 {
                row.display_title = Some(step.to_string());
            }
        }
        let (wire, next) = answer(&current, Mark(step.to_string()), computer.as_ref()).unwrap();
        let held = deliver(&wire, phone.as_ref());
        assert_eq!(held.catalog, current);
        computer = Some(next);
        phone = Some(held);
    }
}

#[test]
fn only_work_names_its_list_and_debug_withholds_both_secrets() {
    use crate::{
        HUB_HELLO_VERSION, HubHello, HubRequest, MAX_HELLO_BYTES, frame,
        hello::{encode_list_changes, encode_phone_hello_for, read_hello},
    };
    let wire = serde_json::json!({
        "hub_hello_version": HUB_HELLO_VERSION, "token": "private-token",
        "list_changes": true, "mark": "private-mark"
    });
    let hello: HubHello = serde_json::from_value(wire).unwrap();
    let first = encode_list_changes("test", None).unwrap();
    let first: serde_json::Value = frame::read(&mut first.as_slice(), MAX_HELLO_BYTES).unwrap();
    assert_eq!(first["list_changes"], true);
    assert!(first.get("mark").is_none());
    let request = encode_list_changes("test", hello.mark.as_ref()).unwrap();
    let read = read_hello(&mut request.as_slice()).unwrap();
    assert_eq!(read.mark, hello.mark);
    let debug = format!("{hello:?}");
    assert!(!debug.contains("private-token") && !debug.contains("private-mark"));
    let encoded = serde_json::to_value(hello).unwrap();
    assert_eq!(encoded["list_changes"], true);
    assert!(encoded["mark"] == "private-mark");
    let plain = encode_phone_hello_for("test", HubRequest::Catalog).unwrap();
    let plain: serde_json::Value = frame::read(&mut plain.as_slice(), MAX_HELLO_BYTES).unwrap();
    assert!(plain.get("list_changes").is_none() && plain.get("mark").is_none());
}

#[test]
fn changes_this_phone_cannot_read_are_never_a_whole_list() {
    let (whole, snapshot) = answer(&list(&[1, 2]), Mark("a".into()), None).unwrap();
    let held = deliver(&whole, None);
    let (same, _) = answer(&list(&[1, 2]), Mark("b".into()), Some(&snapshot)).unwrap();
    for (field, later) in [
        ("removed", json!([{"future_kind": ["box", "1"]}])),
        ("order", json!([{"future_kind": ["box", "1"]}])),
        ("layout", json!({"moved": []})),
        ("rest", json!("later")),
        ("mark", json!(7)),
    ] {
        let mut wire = json!(same);
        wire["changes"][field] = later;
        let wire = serde_json::from_value(wire).expect("the list itself stays readable");
        assert!(assemble(wire, Some(&held)).is_none(), "{field}");
    }
}

/// Phones that are out read this form. Its hashes were worked out apart from
/// this code: SHA-256 over JSON with sorted keys, in base64 without padding.
/// A change that breaks this test sends every such phone back to whole lists.
#[test]
fn the_answer_on_the_wire_stays_as_released() {
    let pinned = json!({
        "changes": {
            "base": "a",
            "mark": "b",
            "row_hashes": [
                "2+WFvYCuaBykMmMR2kRW+UJNySxsi+6QVNMvH7V3uoc",
                "PaK3GlPo3n5Q0hBATcVxWMyFHutjHgtfgLQqen7ANm0"
            ],
            "removed": [
                {
                    "chat": [
                        "box",
                        "old"
                    ]
                }
            ],
            "order": [
                {
                    "terminal": [
                        "box",
                        "w",
                        "two"
                    ]
                },
                {
                    "terminal": [
                        "box",
                        "w",
                        "one"
                    ]
                },
                {
                    "chat": [
                        "box",
                        "new"
                    ]
                }
            ],
            "layout": {
                "changed": "O3vlLEEuIN8vh4Cz8sL/0O9zSC9TYcPXzLs5QD8Zm+Q"
            },
            "rest": "same",
            "check": "9BVlWbJAOFoQHWp439q8r86VZ7OOet82Hv97g7Gqm8E"
        },
        "hub_catalog_version": 5,
        "now_unix_ms": 2,
        "sessions": [
            {
                "session_id": "one",
                "session_name": null,
                "display_title": "Running tests",
                "workspace_id": "w",
                "session_class": "agent",
                "lifecycle": "running",
                "provider_id": "codex",
                "runner_principal": "p",
                "runner_instance": "i",
                "channel_epoch": "c",
                "host_instance_id": "h",
                "terminal_epoch": "t",
                "capabilities": [],
                "launch_program": null,
                "box_id": "box",
                "box_label": "Laptop"
            }
        ],
        "unreachable": [],
        "chat_sessions": [
            {
                "agent_id": "new",
                "provider_id": "codex",
                "box_id": "box",
                "box_label": "Laptop"
            }
        ],
        "layout": {
            "placements": {
                "one": {
                    "desktop": "Work",
                    "project": "dure",
                    "order": 0
                },
                "two": {
                    "desktop": "Work",
                    "project": "dure",
                    "order": 1,
                    "branch": "main"
                }
            },
            "desktop_order": [
                "Work"
            ]
        }
    });
    let list = |sessions: serde_json::Value, chats: serde_json::Value| -> HubCatalog {
        serde_json::from_value(json!({
            "hub_catalog_version": 5, "now_unix_ms": 2, "unreachable": [],
            "sessions": sessions, "chat_sessions": chats
        }))
        .unwrap()
    };
    let now_one = pinned["sessions"][0].clone();
    let (mut old_one, mut two) = (now_one.clone(), now_one.clone());
    old_one["display_title"] = json!("Starting");
    two["session_id"] = json!("two");
    two["display_title"] = json!("Reading");
    let new_chat = pinned["chat_sessions"][0].clone();
    let mut old_chat = new_chat.clone();
    old_chat["agent_id"] = json!("old");
    let before = list(json!([old_one, two]), json!([old_chat]));
    let mut after = list(json!([two, now_one]), json!([new_chat]));
    after.layout = serde_json::from_value(pinned["layout"].clone()).unwrap();

    let (whole, snapshot) = answer(&before, Mark("a".into()), None).unwrap();
    let held = deliver(&whole, None);
    let (reply, _) = answer(&after, Mark("b".into()), Some(&snapshot)).unwrap();
    assert_eq!(json!(reply), pinned);
    let received = assemble(serde_json::from_value(pinned).unwrap(), Some(&held)).unwrap();
    assert_eq!(received.catalog, after);
}
