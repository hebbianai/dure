use super::*;
use crate::keystore::test_file_store;

const VALUE: &str = "mk-4625-a1b2c3d4e5";
const SITE: &str = "/work/site/.git";
const SHOP: &str = "/work/shop/.git";

fn kept_in(root: &Path, keystore: Keystore) -> KeptValues {
    KeptValues {
        root: root.to_path_buf(),
        keystore,
    }
}

fn kept() -> (tempfile::TempDir, KeptValues) {
    let (temporary, keystore) = test_file_store();
    let root = temporary.path().join("qa/.dure");
    (temporary, kept_in(&root, keystore))
}

#[test]
fn a_value_is_read_for_its_own_project_and_after_a_restart() {
    let (_root, kept) = kept();
    let site = kept.keep(SITE, " npm token ", VALUE).unwrap();
    let shop = kept.keep(SHOP, "npm token", "another-value").unwrap();
    assert_ne!(site, shop);
    let restarted = kept_in(&kept.root, kept.keystore.clone());
    assert!(restarted.value(&site, SITE).unwrap().as_slice() == VALUE.as_bytes());
    assert!(restarted.value(&shop, SHOP).unwrap().as_slice() == b"another-value");
    assert_eq!(restarted.value(&site, SHOP).err(), Some(Trouble::Gone));
    assert_eq!(kept.keep(SITE, "npm token", VALUE), Err(Trouble::Taken));
    assert_eq!(restarted.list().unwrap()[0].label, "npm token");
}

#[test]
fn the_list_holds_neither_the_value_nor_its_length() {
    let (_root, kept) = kept();
    let id = kept.keep(SITE, "npm token", VALUE).unwrap();
    let given = Given {
        at_ms: 7,
        agent: "release-fix".into(),
    };
    kept.edit(&id, |entry| entry.last_given = Some(given))
        .unwrap();
    let mut listed: Value =
        serde_json::from_slice(&std::fs::read(kept.root.join(LIST)).unwrap()).unwrap();
    assert!(listed[0]["keptAtMs"].take().is_u64());
    assert_eq!(
        listed,
        json!([{ "id": id, "label": "npm token", "project": SITE, "keptAtMs": null,
                 "lastGiven": { "atMs": 7, "agent": "release-fix" } }])
    );
}

#[test]
fn a_retired_entry_is_never_given_and_stays_until_its_value_is_gone() {
    let (_root, kept) = kept();
    let id = kept.keep(SITE, "npm token", VALUE).unwrap();
    assert_eq!(
        kept.retire(|it| it.id == id).unwrap(),
        std::slice::from_ref(&id)
    );
    assert_eq!(kept.value(&id, SITE).err(), Some(Trouble::Gone));
    let restarted = kept_in(&kept.root, kept.keystore.clone());
    assert!(restarted.list().unwrap()[0].removing);
    // Its label is free for a new value, which has an ID of its own.
    let newer = restarted.keep(SITE, "npm token", "newer-value").unwrap();
    assert_ne!(newer, id);
    restarted.drop_value(&id).unwrap();
    restarted.drop_value(&id).unwrap();
    assert_eq!(restarted.list().unwrap().len(), 1);
    assert!(restarted.value(&newer, SITE).is_ok());
}

#[test]
fn what_is_no_label_or_no_value_is_not_kept() {
    let (_root, kept) = kept();
    let long = "x".repeat(4097);
    for (label, value) in [
        ("", VALUE),
        (VALUE, VALUE),
        ("npm token", "abc"),
        ("npm token", "two\nlines"),
        ("npm token", long.as_str()),
    ] {
        assert_eq!(kept.keep(SITE, label, value), Err(Trouble::Invalid));
    }
    assert!(kept.list().unwrap().is_empty());
    let longest = "x".repeat(4096);
    let id = kept.keep(SITE, "long", &longest).unwrap();
    assert!(kept.value(&id, SITE).unwrap().as_slice() == longest.as_bytes());
}

#[test]
fn a_removed_project_takes_its_own_entries_unless_another_shares_them() {
    let (root, kept) = kept();
    let folder = root.path().join("site");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    let project = project_of(&folder);
    let plain = kept.keep(&project, "npm token", VALUE).unwrap();
    let git = Path::new(&project).join(".git");
    let git = kept
        .keep(git.to_str().unwrap(), "npm token", VALUE)
        .unwrap();
    kept.keep(SHOP, "npm token", VALUE).unwrap();
    assert_eq!(
        kept.of_project(&folder, &[SHOP.into()]).unwrap(),
        [plain, git]
    );
    assert!(kept
        .of_project(&folder, std::slice::from_ref(&folder))
        .unwrap()
        .is_empty());
}

#[test]
fn a_replacement_is_one_change_from_the_old_value_to_the_new() {
    let (_root, kept) = kept();
    let old = kept.keep(SITE, "npm token", VALUE).unwrap();
    // As a crash after the store took the new value leaves it.
    let stray = kept.store(SITE, "npm token", "newer-value").unwrap();
    assert!(kept.value(&old, SITE).is_ok());
    assert_eq!(kept.value(&stray, SITE).err(), Some(Trouble::Gone));
    assert_eq!(
        kept.replace(&old, "newest-value").unwrap(),
        std::slice::from_ref(&old)
    );
    assert_eq!(kept.value(&old, SITE).err(), Some(Trouble::Gone));
    let entries = kept.list().unwrap();
    let offered: Vec<_> = entries.iter().filter(|it| !it.removing).collect();
    assert_eq!(offered.len(), 1);
    assert!(![old.clone(), stray].contains(&offered[0].id));
    assert!(kept.value(&offered[0].id, SITE).unwrap().as_slice() == b"newest-value");
    assert_eq!(kept.replace(&old, "again-value"), Err(Trouble::Gone));
}

fn choice(shown: &str, entry: Option<&str>, keep: Option<&str>) -> Choice {
    Choice {
        shown: shown.into(),
        entry: entry.map(Into::into),
        keep: keep.map(Into::into),
    }
}

#[test]
fn an_agent_that_left_the_project_shown_has_nothing_kept_or_given() {
    let (_root, kept) = kept();
    let typed = || Wiped::new(json!({ "give": { "seq": 3, "value": VALUE } }));
    let store = || Ok(kept.clone());
    let moved = fill(
        store(),
        typed(),
        "give",
        SHOP,
        choice(SITE, None, Some("npm token")),
    );
    assert_eq!(moved.err(), Some(Trouble::Moved));
    assert!(kept.list().unwrap().is_empty());
    // Nor does one the store would refuse go out.
    let refused = Err(Trouble::Store);
    let moved = fill(
        refused,
        typed(),
        "give",
        SHOP,
        choice(SITE, None, Some("npm token")),
    );
    assert_eq!(moved.err(), Some(Trouble::Moved));

    let (body, id, not_kept) = fill(
        store(),
        typed(),
        "give",
        SITE,
        choice(SITE, None, Some("npm token")),
    )
    .unwrap();
    let id = id.unwrap();
    assert_eq!(not_kept, None);
    assert!(body.0["kept"] == json!({ "project": SITE, "entry": &id }));
    let empty = || Wiped::new(json!({ "give": { "seq": 3 } }));
    let moved = fill(
        store(),
        empty(),
        "give",
        SHOP,
        choice(SITE, Some(&id), None),
    );
    assert_eq!(moved.err(), Some(Trouble::Moved));
    let (body, ..) = fill(
        store(),
        empty(),
        "give",
        SITE,
        choice(SITE, Some(&id), None),
    )
    .unwrap();
    assert!(body.0["give"]["value"] == VALUE);
}

#[test]
fn a_typed_value_the_store_refuses_is_given_for_the_same_project_alone() {
    let body = Wiped::new(json!({ "sendFirst": { "value": VALUE } }));
    let asked = choice(SITE, None, Some("npm token"));
    let (body, id, not_kept) = fill(Err(Trouble::Store), body, "sendFirst", SITE, asked).unwrap();
    assert!(body.0["sendFirst"]["value"] == VALUE);
    assert!(body.0["kept"] == json!({ "project": SITE }));
    assert_eq!((id, not_kept), (None, Some("kept_store")));
}

/// A list that can't be read is not written over: it is all that names what
/// the store holds.
#[test]
fn a_damaged_list_is_left_as_it_is() {
    let (_root, kept) = kept();
    std::fs::write(kept.root.join(LIST), b"[{").unwrap();
    assert_eq!(kept.keep(SITE, "npm token", VALUE), Err(Trouble::Store));
    assert_eq!(std::fs::read(kept.root.join(LIST)).unwrap(), b"[{");
}

#[cfg(unix)]
#[test]
fn a_store_that_refuses_keeps_nothing_new_and_leaves_what_it_could_not_remove() {
    use std::os::unix::fs::PermissionsExt as _;
    // Permissions don't stop root, so there is nothing to show then.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let (_root, kept) = kept();
    let id = kept.keep(SITE, "npm token", VALUE).unwrap();
    let store = kept.root.join("team/qa-keys");
    let allow = |mode| {
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o000);
    assert_eq!(kept.keep(SITE, "other", VALUE), Err(Trouble::Store));
    assert_eq!(kept.value(&id, SITE).err(), Some(Trouble::Store));
    kept.retire(|it| it.id == id).unwrap();
    assert_eq!(kept.drop_value(&id), Err(Trouble::Store));
    assert!(kept
        .list()
        .unwrap()
        .iter()
        .any(|it| it.id == id && it.removing));
    allow(0o700);
    kept.drop_value(&id).unwrap();
    assert!(kept.list().unwrap().iter().all(|it| it.id != id));
}
