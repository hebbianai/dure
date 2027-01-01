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

fn deliver(reply: &HubCatalog, base: Option<&HeldCatalog>) -> HeldCatalog {
    let bytes = catalog::encode(reply).unwrap();
    assemble(catalog::read(&mut bytes.as_slice()).unwrap(), base).unwrap()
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
    let (delta, next) = answer(&current, Mark("b".into()), Some(&snapshot)).unwrap();
    assert_eq!(delta.chat_sessions.len(), 1);
    let changes = delta.changes.as_ref().unwrap();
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
    let changes = same.changes.as_mut().unwrap();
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
