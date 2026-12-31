use std::sync::{Arc, Mutex};

use tokio::sync::Barrier;

use super::*;
use crate::keystore::test_file_store;

const VALUE: &str = "mk-4625-a1b2c3d4e5";
const SITE: &str = "/work/site/.git";
const SHOP: &str = "/work/shop/.git";

fn kept_in(root: &Path, keystore: Keystore) -> KeptValues {
    KeptValues {
        root: root.to_path_buf(),
        keystore,
        server: None,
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

/// The kind of request held back, and where the test meets it.
type Held = (&'static str, Arc<Barrier>);

/// Stands in for this computer's backend: it answers a card once, and can hold
/// one kind of request until a test lets it go.
#[derive(Clone)]
struct Backend {
    kept: KeptValues,
    seen: Arc<Mutex<Vec<(&'static str, String)>>>,
    hold: Arc<Mutex<Option<Held>>>,
    refuses: bool,
    /// The connection ends after the request went out.
    fails: bool,
    ends: bool,
    /// Nothing answers `endKept`.
    away: bool,
}

impl Backend {
    fn new(kept: &KeptValues) -> Self {
        Self {
            kept: kept.clone(),
            seen: Arc::default(),
            hold: Arc::default(),
            refuses: false,
            fails: false,
            ends: true,
            away: false,
        }
    }

    fn hold(&self, kind: &'static str) -> Arc<Barrier> {
        let barrier = Arc::new(Barrier::new(2));
        *self.hold.lock().unwrap() = Some((kind, barrier.clone()));
        barrier
    }

    fn seen(&self, kind: &str) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|(each, _)| *each == kind).count()
    }
}

impl Revoke for Backend {
    async fn end_server(&self, server: &Server, id: &str) -> bool {
        let key = self
            .kept
            .at(Some(server.clone()))
            .list()
            .unwrap()
            .into_iter()
            .find(|it| it.id == id)
            .unwrap()
            .store_key();
        assert_eq!(
            self.kept.keystore.read(Item::Kept(&key)).err(),
            Some(KeystoreError::Missing)
        );
        self.seen.lock().unwrap().push(("server", id.to_owned()));
        !self.away && self.ends && &self::server() == server
    }
}

impl Desk for Backend {
    fn store(&self) -> Result<KeptValues, Trouble> {
        Ok(self.kept.clone())
    }

    async fn ask(&self, body: Wiped) -> Result<Value, TeamError> {
        let kinds = ["preview", "give", "endKept"];
        let kind = kinds.into_iter().find(|it| body.0.get(it).is_some());
        let kind = kind.unwrap();
        let earlier = self.seen(kind);
        self.seen.lock().unwrap().push((kind, body.0.to_string()));
        let held = self.hold.lock().unwrap().take_if(|(held, _)| *held == kind);
        if let Some((_, barrier)) = held {
            barrier.wait().await;
            barrier.wait().await;
        }
        Ok(match kind {
            "preview" => json!({ "ready": true, "agentName": "release-fix", "project": SITE }),
            "endKept" if self.away => return Err(TeamError::unreachable()),
            "endKept" => json!({ "ended": self.ends }),
            _ if self.fails => return Err(TeamError::unreachable()),
            _ if self.refuses || earlier > 0 => json!({ "refused": { "refused": "settled" } }),
            _ => json!({ "given": { "state": "held" } }),
        })
    }
}

/// The person's press on the card of request 3.
async fn press(desk: &Backend, value: Option<&str>, choice: Choice) -> Result<Value, TeamError> {
    let mut body = json!({ "give": { "conversation": "c", "seq": 3 } });
    if let Some(value) = value {
        body["give"]["value"] = json!(value);
    }
    hand_over(desk, Wiped::new(body), choice).await
}

/// Long enough for a request that nothing holds back to go through.
async fn a_while() {
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
}

#[tokio::test]
async fn two_presses_at_once_give_and_keep_one_value() {
    let (_root, kept) = kept();
    let desk = Backend::new(&kept);
    let typed = || press(&desk, Some(VALUE), choice(SITE, None, Some("npm token")));
    let (first, second) = tokio::join!(typed(), typed());
    let answers = [first.ok().unwrap(), second.ok().unwrap()];
    assert_eq!(
        answers.iter().filter(|it| it["given"].is_object()).count(),
        1
    );
    // The one that was refused leaves the value of the other alone.
    let entries = kept.list().unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].last_given.is_some() && kept.value(&entries[0].id, SITE).is_ok());
    // The person's name for it stays on this computer.
    let named = |(_, body): &(&str, String)| body.contains("npm token");
    assert!(!desk.seen.lock().unwrap().iter().any(named));

    let desk = Backend::new(&kept);
    let again = || press(&desk, None, choice(SITE, Some(&entries[0].id), None));
    let (first, second) = tokio::join!(again(), again());
    let answers = [first.ok().unwrap(), second.ok().unwrap()];
    assert_eq!(
        answers.iter().filter(|it| it["given"].is_object()).count(),
        1
    );
}

#[tokio::test]
async fn a_change_during_a_give_waits_and_then_ends_it() {
    for replaces in [false, true] {
        let (_root, kept) = kept();
        let id = kept.keep(SITE, "npm token", VALUE).unwrap();
        let desk = Backend::new(&kept);
        let held = desk.hold("give");
        let change = async {
            held.wait().await;
            let id = id.clone();
            let request = if replaces {
                let value = "newer-value".into();
                KeptRequest::Replace {
                    id: id.clone(),
                    value,
                }
            } else {
                KeptRequest::Forget { id: id.clone() }
            };
            let lets_go = async {
                a_while().await;
                assert_eq!(desk.seen("endKept"), 0);
                assert!(kept.value(&id, SITE).is_ok());
                held.wait().await;
            };
            tokio::join!(manage(&desk, request), lets_go).0
        };
        let give = press(&desk, None, choice(SITE, Some(&id), None));
        let (given, changed) = tokio::join!(give, change);
        assert!(given.ok().unwrap()["given"].is_object());
        assert_eq!(changed.ok().unwrap()["left"], 0);
        let order: Vec<_> = desk.seen.lock().unwrap().iter().map(|it| it.0).collect();
        assert_eq!(order, ["preview", "give", "endKept"]);
        assert_eq!(kept.value(&id, SITE).err(), Some(Trouble::Gone));
        assert_eq!(kept.list().unwrap().len(), usize::from(replaces));
    }
}

#[tokio::test]
async fn a_give_during_a_change_gives_nothing() {
    for replaces in [false, true] {
        let (_root, kept) = kept();
        let id = kept.keep(SITE, "npm token", VALUE).unwrap();
        let desk = Backend::new(&kept);
        let held = desk.hold("endKept");
        let request = if replaces {
            let value = "newer-value".into();
            KeptRequest::Replace {
                id: id.clone(),
                value,
            }
        } else {
            KeptRequest::Forget { id: id.clone() }
        };
        let give = async {
            held.wait().await;
            let lets_go = async {
                a_while().await;
                assert_eq!(desk.seen("preview"), 0);
                held.wait().await;
            };
            let late = press(&desk, None, choice(SITE, Some(&id), None));
            tokio::join!(late, lets_go).0
        };
        let (changed, given) = tokio::join!(manage(&desk, request), give);
        assert!(changed.is_ok());
        assert_eq!(given.err().unwrap().because, Some("kept_gone"));
        assert_eq!(desk.seen("give"), 0);
    }
}

#[tokio::test]
async fn a_typed_value_is_not_kept_when_refused_or_when_nobody_knows() {
    let (_root, kept) = kept();
    let typed = || choice(SITE, None, Some("npm token"));
    let mut desk = Backend::new(&kept);
    desk.refuses = true;
    let answer = press(&desk, Some(VALUE), typed()).await;
    assert!(answer.ok().unwrap()["refused"].is_object());
    assert!(kept.list().unwrap().is_empty());
    assert_eq!(desk.seen("endKept"), 1);

    let mut desk = Backend::new(&kept);
    desk.fails = true;
    assert!(press(&desk, Some(VALUE), typed()).await.is_err());
    assert!(kept.list().unwrap().is_empty());
    assert_eq!(desk.seen("endKept"), 1);
    // With the backend still away, Settings has it to try again.
    desk.ends = false;
    assert!(press(&desk, Some(VALUE), typed()).await.is_err());
    let left = kept.list().unwrap();
    assert!(left.len() == 1 && left[0].removing);
    assert_eq!(
        kept.keystore.read(Item::Kept(&left[0].id)).err(),
        Some(KeystoreError::Missing)
    );
    // One kept before stays.
    let id = kept.keep(SITE, "other", VALUE).unwrap();
    let earlier = press(&desk, None, choice(SITE, Some(&id), None)).await;
    assert!(earlier.is_err() && kept.value(&id, SITE).is_ok());
}

/// Two apps can share this folder; each opens it for itself.
#[test]
fn two_writers_lose_nothing_and_never_offer_one_name_twice() {
    let (_root, kept) = kept();
    let start = Arc::new(std::sync::Barrier::new(2));
    let writers: Vec<_> = (0..2)
        .map(|writer| {
            let kept = kept_in(&kept.root, kept.keystore.clone());
            let start = start.clone();
            std::thread::spawn(move || {
                let mut same = 0;
                for each in 0..15 {
                    start.wait();
                    kept.keep(SITE, &format!("{writer}-{each}"), VALUE).unwrap();
                    start.wait();
                    match kept.keep(SHOP, &format!("same-{each}"), VALUE) {
                        Ok(_) => same += 1,
                        Err(trouble) => assert_eq!(trouble, Trouble::Taken),
                    }
                }
                same
            })
        })
        .collect();
    let same: usize = writers.into_iter().map(|it| it.join().unwrap()).sum();
    assert_eq!(same, 15);
    let entries = kept.list().unwrap();
    assert_eq!(entries.len(), 45);
    for entry in &entries {
        assert!(!entry.removing && kept.value(&entry.id, &entry.project).is_ok());
    }
}

#[tokio::test]
async fn a_removed_project_tells_what_is_left() {
    let (root, kept) = kept();
    let folder = root.path().join("site");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.to_str().unwrap().to_owned();
    let id = kept.keep(&project_of(&folder), "npm token", VALUE).unwrap();
    let removes = |others: Vec<String>| {
        let folder = folder.clone();
        KeptRequest::ForgetProject {
            folder,
            others,
            server: None,
        }
    };
    let mut desk = Backend::new(&kept);
    // Another project of the app shares it.
    let shared = manage(&desk, removes(vec![folder.clone()])).await;
    assert_eq!(shared.ok().unwrap(), json!({ "removed": 0, "left": 0 }));
    assert!(!kept.list().unwrap()[0].removing);
    desk.ends = false;
    let left = manage(&desk, removes(Vec::new())).await;
    assert_eq!(left.ok().unwrap(), json!({ "removed": 0, "left": 1 }));
    let entry = &kept.list().unwrap()[0];
    assert!(entry.id == id && entry.removing);
    // None could even be marked.
    std::fs::write(kept.root.join(LIST), b"[{").unwrap();
    let unmarked = manage(&desk, removes(Vec::new())).await;
    assert_eq!(unmarked.err().unwrap().because, Some("kept_store"));
}

/// An entry whose grants nobody could end stays, to be tried again. The
/// Windows app can't give its backend a value yet, so there none can be open.
#[tokio::test]
async fn without_an_answer_an_entry_goes_only_where_none_was_ever_given() {
    let (_root, kept) = kept();
    let id = kept.keep(SITE, "npm token", VALUE).unwrap();
    let mut desk = Backend::new(&kept);
    desk.away = true;
    let answer = manage(&desk, KeptRequest::Forget { id: id.clone() }).await;
    let gone = usize::from(cfg!(windows));
    let expected = json!({ "removed": gone, "left": 1 - gone });
    assert_eq!(answer.ok().unwrap(), expected);
    assert_eq!(kept.list().unwrap().len(), 1 - gone);
    assert!(kept.value(&id, SITE).is_err());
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

fn server() -> Server {
    Server {
        profile: "build".into(),
        identity: "proved-login".into(),
        login: "deploy".into(),
        host: "build".into(),
        port: 22,
    }
}

fn save_on_server(kept: &KeptValues, until: u64) -> String {
    let typed = Wiped::new(json!({"action":{"give":{"value":VALUE}}}));
    let (body, id, problem) = kept
        .prepare(SITE, choice(SITE, None, Some("token")), typed, until)
        .ok()
        .unwrap();
    let id = id.unwrap();
    assert_eq!(problem, None);
    assert!(body.0["action"]["give"]["value"] == VALUE);
    assert_eq!(body.0["kept"], json!({"project":SITE,"entry":&id}));
    kept.promote(&id, None).unwrap();
    id
}

#[test]
fn only_the_proved_login_and_recorded_folder_can_reuse_a_server_entry() {
    let (_root, local) = kept();
    let there = local.at(Some(server()));
    let until = now_ms() + 10_000;
    let id = save_on_server(&there, until);
    // Close the app and open it again.
    let reopened = kept_in(&local.root, local.keystore.clone());
    assert!(!reopened.root.join(LIST).exists());
    assert!(!std::fs::read_to_string(reopened.root.join(SERVERS))
        .unwrap()
        .contains(VALUE));
    let listed = reopened.listed(None).unwrap();
    assert!(!listed.to_string().contains(VALUE));
    assert!(!listed.to_string().contains("proved-login"));
    assert_eq!(listed["values"][0]["computer"], "deploy@build:22");
    let profiles = [
        None,
        Some(Server {
            identity: "other-account-or-host".into(),
            ..server()
        }),
        Some(Server {
            profile: "other".into(),
            ..server()
        }),
    ];
    for profile in profiles {
        let other = reopened.at(profile);
        assert_eq!(
            other.listed(Some(SITE.into())).unwrap()["values"],
            json!([])
        );
        assert_eq!(other.value(&id, SITE).err(), Some(Trouble::Gone));
        other.keep(SITE, "token", "different-value").unwrap();
    }
    let same_login = reopened.at(Some(server()));
    let offer = || Wiped::new(json!({"sendFirst":{"label":"Build"}}));
    let saved = || choice(SITE, Some(&id), None);
    assert_eq!(
        same_login.prepare(SHOP, saved(), offer(), until).err(),
        Some(Trouble::Moved)
    );
    assert_eq!(same_login.value(&id, SHOP).err(), Some(Trouble::Gone));
    let (sent, _, _) = same_login
        .prepare(SITE, saved(), offer(), until - 1)
        .ok()
        .unwrap();
    assert!(sent.0["sendFirst"]["value"] == VALUE);
    assert_eq!(sent.0["kept"]["entry"], id);
    assert_eq!(same_login.list().unwrap()[0].until_ms, Some(until));
    there
        .edit(&id, |entry| entry.project = SHOP.into())
        .unwrap();
    assert_eq!(there.value(&id, SHOP).err(), Some(Trouble::Gone));
    there
        .edit(&id, |entry| entry.project = SITE.into())
        .unwrap();
    there.retire(|_| true).unwrap();
    assert_eq!(
        same_login.prepare(SITE, saved(), offer(), until).err(),
        Some(Trouble::Gone)
    );
}

#[tokio::test]
async fn offline_forget_and_replace_delete_here_and_retry_only_the_old_id_after_restart() {
    for replace in [false, true] {
        let (_root, local) = kept();
        let there = local.at(Some(server()));
        let until = now_ms() + 60_000;
        let id = save_on_server(&there, until);
        let mut desk = Backend::new(&local);
        desk.away = true;
        let request = if replace {
            KeptRequest::Replace {
                id: id.clone(),
                value: "replacement".into(),
            }
        } else {
            KeptRequest::Forget { id: id.clone() }
        };
        assert_eq!(manage(&desk, request).await.ok().unwrap()["left"], 1);
        let restarted = Backend::new(&kept_in(&local.root, local.keystore.clone()));
        let list = manage(&restarted, KeptRequest::List { target: None })
            .await
            .ok()
            .unwrap();
        assert_eq!(list["values"][0]["pendingUntilMs"], until);
        assert_eq!(list["values"][0]["removing"], true);
        assert_eq!(
            there.listed(Some(SITE.into())).unwrap()["values"]
                .as_array()
                .unwrap()
                .len(),
            usize::from(replace)
        );
        assert_eq!(
            manage(&restarted, KeptRequest::Forget { id: id.clone() })
                .await
                .ok()
                .unwrap()["left"],
            0
        );
        assert_eq!(*restarted.seen.lock().unwrap(), [("server", id)]);
        let after = there.list().unwrap();
        assert_eq!(after.len(), usize::from(replace));
        if replace {
            assert_eq!(after[0].until_ms, None);
            assert!(there.value(&after[0].id, SITE).unwrap().as_slice() == b"replacement");
        }
    }
}

#[tokio::test]
async fn offline_project_and_server_removal_forget_past_keys_for_only_that_login() {
    for whole in [false, true] {
        let (_root, local) = kept();
        let there = local.at(Some(server()));
        let id = save_on_server(&there, now_ms() + 60_000);
        let other = local.at(Some(Server {
            identity: "old-key".into(),
            ..server()
        }));
        let earlier = save_on_server(&other, now_ms() + 60_000);
        let unrelated = local.at(Some(Server {
            login: "other".into(),
            identity: "other".into(),
            ..server()
        }));
        let safe = save_on_server(&unrelated, now_ms() + 60_000);
        let shop = there.keep(SHOP, "key", VALUE).unwrap();
        there.promote(&shop, None).unwrap();
        let server = Login {
            login: "deploy".into(),
            host: "build".into(),
            port: 22,
        };
        let request = if whole {
            KeptRequest::ForgetServer { server }
        } else {
            KeptRequest::ForgetProject {
                folder: SITE.into(),
                server: Some(server),
                others: vec![],
            }
        };
        let mut desk = Backend::new(&local);
        desk.away = true;
        assert_eq!(manage(&desk, request).await.unwrap()["left"], 2);
        assert_eq!(desk.seen("server"), 2);
        let restart = kept_in(&local.root, local.keystore.clone());
        let listed = restart.listed(None).unwrap();
        assert_eq!(listed["values"][0]["removing"], true);
        assert_eq!(listed["values"][1]["removing"], true);
        assert!(there.value(&id, SITE).is_err());
        assert!(other.value(&earlier, SITE).is_err());
        assert!(unrelated.value(&safe, SITE).is_ok());
        assert_eq!(there.value(&shop, SHOP).is_ok(), !whole);
        there.edit(&id, |entry| entry.until_ms = Some(1)).unwrap();
        let remaining = restart.listed(None).unwrap();
        assert_eq!(
            remaining["values"].as_array().unwrap().len(),
            2 + usize::from(!whole)
        );
    }
}

fn typed() -> Wiped {
    Wiped::new(json!({"action":{"give":{"value":VALUE}}}))
}

fn target() -> (String, String) {
    (SITE.into(), "agent".into())
}

#[tokio::test]
async fn forget_and_local_give_finish_while_a_server_give_is_waiting() {
    let (_root, local) = kept();
    let there = local.at(Some(server()));
    let desk = Backend::new(&local);
    let gate = Barrier::new(2);
    let give = there.clone().deliver(
        &desk,
        target(),
        choice(SITE, None, Some("token")),
        typed(),
        now_ms() + 60_000,
        |_| async {
            gate.wait().await;
            gate.wait().await;
            Ok(json!({"cards":[{"state":"held"}]}))
        },
    );
    let forget = async {
        gate.wait().await;
        let id = there.list().unwrap()[0].id.clone();
        assert!(there.value(&id, SITE).is_err());
        let removed = manage(&desk, KeptRequest::Forget { id }).await.unwrap();
        assert_eq!(removed["left"], 0);
        assert_eq!(desk.seen("server"), 1);
        assert!(there.list().unwrap().is_empty());
        let given = press(&desk, Some(VALUE), choice(SITE, None, Some("token")))
            .await
            .unwrap();
        assert_eq!(given["given"]["state"], "held");
        gate.wait().await;
    };
    let (reply, ()) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(give, forget)
    })
    .await
    .unwrap();
    assert_eq!(reply.unwrap()["notKept"], "kept_gone");
    assert!(there.list().unwrap().is_empty());
}

#[tokio::test]
async fn refused_and_lost_server_saves_revoke_and_free_the_name_for_retry() {
    let (_root, local) = kept();
    let there = local.at(Some(server()));
    let mut desk = Backend::new(&local);
    let until = now_ms() + 60_000;
    for lost in [false, true] {
        desk.away = lost;
        let sent = there
            .clone()
            .deliver(
                &desk,
                target(),
                choice(SITE, None, Some("token")),
                typed(),
                until,
                |_| async {
                    if lost {
                        Err(TeamError::unreachable())
                    } else {
                        Ok(json!({"refused":{}}))
                    }
                },
            )
            .await;
        assert_eq!(sent.is_err(), lost);
        let entries = there.list().unwrap();
        assert_eq!(entries.len(), usize::from(lost));
        if lost {
            assert!(entries[0].removing && entries[0].deleted);
        }
    }
    assert_eq!(desk.seen("server"), 2);
    let sent = there
        .clone()
        .deliver(
            &desk,
            target(),
            choice(SITE, None, Some("token")),
            typed(),
            until,
            |_| async { Ok(json!({"accepted":{"seq":3}})) },
        )
        .await
        .unwrap();
    assert!(sent.get("notKept").is_none());
    let kept = there.listed(Some(SITE.into())).unwrap();
    assert_eq!(kept["values"][0]["lastGiven"]["agent"], "agent");
}

#[test]
fn crash_before_send_leaves_a_removable_reservation_and_the_label_is_still_free() {
    let (_root, local) = kept();
    let there = local.at(Some(server()));
    let until = now_ms() + 60_000;
    let (_, id, _) = there
        .prepare(SITE, choice(SITE, None, Some("token")), typed(), until)
        .unwrap();
    let restarted = kept_in(&local.root, local.keystore.clone());
    assert_eq!(
        restarted.listed(None).unwrap()["values"][0]["pendingUntilMs"],
        until
    );
    assert!(there.value(&id.clone().unwrap(), SITE).is_err());
    let saved = save_on_server(&there, until);
    assert_eq!(there.promote(&id.unwrap(), None), Err(Trouble::Taken));
    assert!(there.value(&saved, SITE).is_ok());
}
