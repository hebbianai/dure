use super::*;
use serde_json::{Value, json};

/// A box as the main window publishes it, signing in with `auth`.
fn published(id: &str, auth: &str) -> Value {
    json!({
        "id": id, "name": "Build box", "host": "box.example", "port": 2222,
        "user": "dev", "auth": auth, "secret_id": "secret-1", "key_path": "/keys/box",
        "ssh_config_alias": "box", "known_hosts_name": "box-trust",
        "route_digest": "route.files",
    })
}

fn of(boxes: &[Value]) -> Vec<BoxAccess> {
    let layout: SidebarLayout = serde_json::from_value(json!({
        "placements": {}, "desktop_order": ["Work"], "remote_hosts": boxes,
    }))
    .unwrap();
    BoxAccess::of_layout(&layout)
}

fn fields(access: &BoxAccess) -> Vec<String> {
    let written = serde_json::to_value(access).unwrap();
    written.as_object().unwrap().keys().cloned().collect()
}

/// Every field a hub is told of a box, and nothing else. A field added to
/// these types, above all a secret or the name of one, fails here until this
/// list is changed on purpose, which needs the security review of #1246.
#[test]
fn a_hub_is_told_exactly_these_fields_of_a_box() {
    for auth in ["key", "auto"] {
        let access = of(&[published("box-1", auth)]);
        let mut told = fields(&access[0]);
        told.sort();
        assert_eq!(
            told,
            [
                "auth",
                "host",
                "id",
                "key_path",
                "known_hosts_name",
                "port",
                "route_digest",
                "ssh_config_alias",
                "user",
            ],
            "{auth}"
        );
        let written = serde_json::to_value(&access[0]).unwrap();
        assert_eq!(written["auth"], auth);
        assert_eq!(
            serde_json::from_value::<BoxAccess>(written).unwrap(),
            access[0]
        );
    }
}

/// A box that signs in with a password is told by that alone: not where it
/// is, who signs in, or which stored password it takes.
#[test]
fn a_password_box_is_told_by_its_id_alone() {
    let access = of(&[published("box-1", "password")]);
    assert_eq!(
        serde_json::to_value(&access).unwrap(),
        json!([{ "id": "box-1", "auth": "password" }])
    );
}

#[test]
fn a_box_this_hub_cannot_reach_by_key_or_name_is_left_out() {
    let mut named = published("box-2", "key");
    named
        .as_object_mut()
        .unwrap()
        .retain(|field, _| field == "id" || field == "name");
    let access = of(&[
        published("box-1", "agent"),
        named,
        published("box-3", "key"),
    ]);
    let told: Vec<_> = access.iter().map(|one| one.id.as_str()).collect();
    assert_eq!(told, ["box-3"]);
}

/// A later screen's box this hub can't read is left out, never the others.
#[test]
fn an_unreadable_box_does_not_take_the_others_with_it() {
    let known = serde_json::to_value(&of(&[published("box-1", "key")])[0]).unwrap();
    let list = json!([
        { "id": "box-2", "auth": "certificate", "host": "x" },
        { "id": "box-3", "auth": "key" },
        "box-4",
        known,
    ]);
    let read = readable(list).unwrap();
    assert_eq!(read, of(&[published("box-1", "key")]));
}

#[test]
fn the_debug_text_says_no_address() {
    let access = of(&[published("box-1", "key"), published("box-2", "password")]);
    assert_eq!(
        format!("{access:?}"),
        "[BoxAccess(box-1, key), BoxAccess(box-2, password)]"
    );
    let BoxLogin::Key(address) = &access[0].login else {
        panic!("a key box");
    };
    assert_eq!(format!("{address:?}"), "BoxAddress(..)");
}
