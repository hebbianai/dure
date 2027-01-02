use std::cell::RefCell;

use super::super::keystore::{test_file_store, Item};
use super::super::record::Organizations;
use super::*;

/// A hub that answers as scripted, and says what it was asked (its status
/// aside).
struct Scripted {
    fingerprint: RefCell<Result<String, HostingError>>,
    create: Result<Value, HostingError>,
    seal: Result<Value, HostingError>,
    delete: RefCell<Result<(), HostingError>>,
    list: RefCell<Result<Vec<Value>, HostingError>>,
    asked: RefCell<Vec<(String, Value)>>,
}

const ORGANIZATION: &str = "org-harbor";

/// The hub a founding is asked of, and another channel's.
fn hub_a() -> String {
    format!("SHA256:{}", "A".repeat(43))
}

fn hub_b() -> String {
    format!("SHA256:{}", "B".repeat(43))
}

fn created() -> Value {
    json!({
        "organizationId": ORGANIZATION,
        "principal": "prn-ada",
        "device": "mdev-ada1",
        "handle": "ada",
        "host": {
            "serverId": "server-1",
            "fingerprint": hub_a(),
            "relay": "relay.example:443",
        },
    })
}

fn done() -> Result<Value, HostingError> {
    Ok(json!({ "schemaVersion": 1, "reply": { "reply": "done" } }))
}

fn failed() -> HostingError {
    HostingError::Hub("phone_hub_failed".into())
}

fn listed(state: &str) -> Result<Vec<Value>, HostingError> {
    Ok(vec![
        json!({ "organizationId": ORGANIZATION, "name": "Harbor", "state": state }),
    ])
}

impl Scripted {
    fn sealing(seal: Result<Value, HostingError>) -> Self {
        Self {
            fingerprint: RefCell::new(Ok(hub_a())),
            create: Ok(created()),
            seal,
            delete: RefCell::new(Ok(())),
            list: RefCell::new(Ok(Vec::new())),
            asked: RefCell::new(Vec::new()),
        }
    }

    fn creating(create: Result<Value, HostingError>) -> Self {
        Self {
            create,
            ..Self::sealing(done())
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked
            .borrow()
            .iter()
            .map(|(op, _)| op.clone())
            .collect()
    }

    fn ask(&self, op: &str, request: Value) {
        self.asked.borrow_mut().push((op.into(), request));
    }

    /// The keys the founding named.
    fn keys(&self) -> [PublicKey; 2] {
        let asked = self.asked.borrow();
        let create = &asked[0].1;
        [
            serde_json::from_value(create["personKey"].clone()).unwrap(),
            serde_json::from_value(create["deviceKey"].clone()).unwrap(),
        ]
    }
}

impl HostingHub for Scripted {
    fn fingerprint(&self) -> Result<String, HostingError> {
        self.fingerprint.borrow().clone()
    }

    fn team_create(&self, request: &Value) -> Result<Value, HostingError> {
        self.ask("create", request.clone());
        self.create.clone()
    }

    fn team_seal(&self, request: &Value) -> Result<Value, HostingError> {
        self.ask("seal", request.clone());
        self.seal.clone()
    }

    fn team_delete(&self, organization: &OrgId) -> Result<(), HostingError> {
        self.ask("delete", json!(organization));
        self.delete.borrow().clone()
    }

    fn team_list(&self) -> Result<Vec<Value>, HostingError> {
        self.ask("list", Value::Null);
        self.list.borrow().clone()
    }
}

fn founding() -> Founding {
    Founding {
        name: FoundingName::Team("Harbor".into()),
        display_name: "Ada".into(),
        device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
        client_id: ClientId::new("found-1").unwrap(),
    }
}

/// A device with no organization yet, on a test keystore: nobody is asked.
fn device() -> (tempfile::TempDir, DeviceClient) {
    let (home, keystore) = test_file_store();
    let organizations = Organizations::new(home.path(), keystore);
    (home, DeviceClient::new(organizations))
}

fn record(client: &DeviceClient) -> Option<Kept> {
    client
        .organizations
        .find(&OrgId::new(ORGANIZATION).unwrap())
        .unwrap()
}

fn has_key(client: &DeviceClient, key: &PublicKey) -> bool {
    client.organizations.keystore().read(Item::Key(key)).is_ok()
}

fn noted(client: &DeviceClient) -> Vec<FoundingNote> {
    client
        .organizations
        .notes(Note::Founding)
        .iter()
        .map(|(_, body)| serde_json::from_slice(body).unwrap())
        .collect()
}

/// Nothing of the founding is left here: no record, no keys, no note.
fn nothing_left(client: &DeviceClient, hub: &Scripted) {
    assert!(record(client).is_none());
    for key in hub.keys() {
        assert!(!has_key(client, &key), "a key stayed");
    }
    assert!(noted(client).is_empty(), "a note stayed");
}

#[test]
fn work_uses_a_required_name_that_an_older_hub_cannot_read_as_text() {
    let (_home, client) = device();
    let hub = Scripted::sealing(done());
    let mut work = founding();
    work.name = FoundingName::Questions {
        name: "Harbor".into(),
    };
    let kept = found(&client, &hub, &work, seal_window()).unwrap();
    assert_eq!(kept.joined().name, "Harbor");
    let asked = hub.asked.borrow();
    let name = &asked[0].1["name"];
    assert_eq!(name, &json!({ "agentQuestions": "Harbor" }));
    assert!(serde_json::from_value::<String>(name.clone()).is_err());
}

#[test]
fn an_owner_founds_an_organization_and_seals_it_with_the_keys_it_made() {
    let (_home, client) = device();
    let hub = Scripted::sealing(done());
    let kept = found(&client, &hub, &founding(), seal_window()).unwrap();
    assert_eq!(hub.asked(), ["create", "seal"]);
    let asked = hub.asked.borrow();
    // The founding names the keys this app made, which the record keeps.
    let joined = kept.joined();
    assert_eq!(joined.name, "Harbor");
    assert_eq!(asked[0].1["name"], "Harbor");
    assert_eq!(
        asked[0].1["personKey"],
        json!(joined.person_key.to_string())
    );
    assert_eq!(
        asked[0].1["deviceKey"],
        json!(joined.device_key.to_string())
    );
    assert_eq!(joined.root_key, joined.person_key);
    assert!(joined.founded_here());
    // The seal is the command frame as signed, with its attestation.
    let seal = &asked[1].1;
    assert_eq!(seal["organizationId"], ORGANIZATION);
    let command: Value = serde_json::from_str(seal["command"].as_str().unwrap()).unwrap();
    assert_eq!(command["document"]["do"], "seal", "{command}");
    assert!(seal["attestation"].is_object());
    drop(asked);
    assert!(record(&client).is_some());
    for key in hub.keys() {
        assert!(has_key(&client, &key));
    }
    assert!(
        noted(&client).is_empty(),
        "a finished founding keeps no note"
    );
}

#[test]
fn a_refused_seal_takes_the_organization_back_out_and_leaves_nothing_here() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Ok(json!({ "refused": { "refused": "seal_late" } })));
    let failed = found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert!(matches!(failed, NotFounded::Hub(HostingError::Refused(_))));
    assert_eq!(hub.asked(), ["create", "seal", "delete"]);
    nothing_left(&client, &hub);
}

#[test]
fn a_seal_past_the_hub_s_window_is_not_sent() {
    let (_home, client) = device();
    let hub = Scripted::sealing(done());
    let failed = found(&client, &hub, &founding(), Duration::ZERO).unwrap_err();
    assert!(matches!(failed, NotFounded::Late));
    assert_eq!(hub.asked(), ["create", "delete"]);
    nothing_left(&client, &hub);
}

#[test]
fn a_seal_answered_with_anything_but_done_is_taken_back_out() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Ok(json!({ "reply": { "reply": "posted", "seq": 1 } })));
    let failed = found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert!(matches!(failed, NotFounded::Answer));
    assert_eq!(hub.asked(), ["create", "seal", "delete"]);
    nothing_left(&client, &hub);
}

/// A refused or unanswered founding leaves only the keys this app made: an
/// organization the hub may have founded unsealed is its to delete.
#[test]
fn a_founding_the_hub_refused_or_did_not_answer_leaves_no_keys() {
    for create in [
        Err(HostingError::Refused(json!({ "refused": "name_taken" }))),
        Err(failed()),
        // No id to take out: the hub's own sweep does.
        Ok(json!({ "organizationId": 7 })),
    ] {
        let (_home, client) = device();
        let hub = Scripted::creating(create);
        found(&client, &hub, &founding(), seal_window()).unwrap_err();
        assert_eq!(hub.asked(), ["create"]);
        nothing_left(&client, &hub);
    }
}

#[test]
fn an_answer_that_names_the_organization_and_no_more_takes_it_back_out() {
    let (_home, client) = device();
    let hub = Scripted::creating(Ok(json!({ "organizationId": ORGANIZATION })));
    let failed = found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert!(matches!(failed, NotFounded::Answer));
    assert_eq!(hub.asked(), ["create", "delete"]);
    nothing_left(&client, &hub);
}

/// An undo the hub can't take keeps the founding noted, record and keys and
/// all; settling later finishes it once the hub answers.
#[test]
fn an_undo_the_hub_did_not_take_stays_noted_until_settled() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Ok(json!({ "refused": { "refused": "seal_late" } })));
    *hub.delete.borrow_mut() = Err(failed());
    found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert_eq!(hub.asked(), ["create", "seal", "delete"]);
    let notes = noted(&client);
    assert_eq!(notes.len(), 1);
    assert_eq!(
        notes[0].organization,
        Some(OrgId::new(ORGANIZATION).unwrap())
    );
    assert!(record(&client).is_some());

    *hub.delete.borrow_mut() = Ok(());
    *hub.list.borrow_mut() = listed("unsealed");
    settle_foundings(&client, &hub);
    assert_eq!(hub.asked(), ["create", "seal", "delete", "list", "delete"]);
    nothing_left(&client, &hub);
}

#[test]
fn an_unanswered_seal_counts_once_the_hub_lists_it_sealed() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Err(failed()));
    *hub.list.borrow_mut() = listed("active");
    let kept = found(&client, &hub, &founding(), seal_window()).unwrap();
    assert_eq!(hub.asked(), ["create", "seal", "list"]);
    assert!(kept.joined().founded_here());
    assert!(noted(&client).is_empty());
}

#[test]
fn an_unanswered_seal_the_hub_lists_unsealed_is_taken_back_out() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Err(failed()));
    *hub.list.borrow_mut() = listed("unsealed");
    found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert_eq!(hub.asked(), ["create", "seal", "list", "delete"]);
    nothing_left(&client, &hub);
}

#[test]
fn an_unanswered_seal_the_hub_can_t_say_of_stays_noted_until_it_can() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Err(failed()));
    *hub.list.borrow_mut() = Err(failed());
    let failed_now = found(&client, &hub, &founding(), seal_window()).unwrap_err();
    // Not a failure the window may found again over: not known yet.
    assert!(matches!(failed_now, NotFounded::Unsettled));
    assert_eq!(noted(&client).len(), 1);
    assert!(record(&client).is_some());

    // Still not known: it stays.
    settle_foundings(&client, &hub);
    assert_eq!(noted(&client).len(), 1);

    // Sealed after all: the note goes, and the organization stays.
    *hub.list.borrow_mut() = listed("active");
    settle_foundings(&client, &hub);
    assert!(noted(&client).is_empty());
    assert!(record(&client).is_some());
    for key in hub.keys() {
        assert!(has_key(&client, &key));
    }
}

/// A note is not sealed, so one another program wrote must not take away a
/// membership: one naming a record this device joined drops nothing of it.
#[test]
fn a_note_naming_a_joined_record_forgets_nothing_of_it() {
    let organization = super::super::test_host::Organization::new();
    let member = &organization.member;
    let client = DeviceClient::new(member.organizations.clone());
    let joined = member.kept.joined();
    let note = FoundingNote {
        hub: hub_a(),
        client_id: ClientId::new("planted").unwrap(),
        keystore_class: joined.keystore_class.clone(),
        person_key: joined.person_key,
        device_key: joined.device_key,
        organization: Some(joined.organization.clone()),
    };
    let id = Organizations::new_note_id().unwrap();
    client
        .organizations
        .note(Note::Founding, &id, &serde_json::to_vec(&note).unwrap())
        .unwrap();
    let hub = Scripted::sealing(done());
    settle_foundings(&client, &hub);
    assert!(client
        .organizations
        .find(&joined.organization)
        .unwrap()
        .is_some());
    assert!(has_key(&client, &joined.person_key));
    assert!(has_key(&client, &joined.device_key));
    assert!(noted(&client).is_empty());
    // Nor is the hub asked to delete anything on its word.
    assert!(!hub.asked().contains(&"delete".to_owned()));
}

/// A note naming keys this device does not hold founded nothing here: the
/// hub is not asked to delete what it names, unsealed or not.
#[test]
fn a_note_naming_keys_this_device_does_not_hold_undoes_nothing() {
    let (_home, client) = device();
    let note = FoundingNote {
        hub: hub_a(),
        client_id: ClientId::new("planted").unwrap(),
        keystore_class: client.organizations.keystore().class().name(),
        person_key: super::super::keys::test_key(1),
        device_key: super::super::keys::test_key(2),
        organization: Some(OrgId::new(ORGANIZATION).unwrap()),
    };
    let id = Organizations::new_note_id().unwrap();
    client
        .organizations
        .note(Note::Founding, &id, &serde_json::to_vec(&note).unwrap())
        .unwrap();
    let hub = Scripted::sealing(done());
    *hub.list.borrow_mut() = listed("unsealed");
    settle_foundings(&client, &hub);
    assert_eq!(hub.asked(), ["list"]);
    assert!(noted(&client).is_empty());
}

/// A hub newer than this build may list a state it does not know: that is
/// no reason to undo, and the founding stays noted.
#[test]
fn a_state_this_build_does_not_know_undoes_nothing() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Err(failed()));
    *hub.list.borrow_mut() = Err(failed());
    found(&client, &hub, &founding(), seal_window()).unwrap_err();
    for state in [
        listed("archived"),
        Ok(vec![json!({ "organizationId": ORGANIZATION })]),
    ] {
        *hub.list.borrow_mut() = state;
        settle_foundings(&client, &hub);
        assert_eq!(noted(&client).len(), 1);
        assert!(record(&client).is_some());
    }
    assert!(!hub.asked().contains(&"delete".to_owned()));
}

#[test]
fn settling_leaves_a_founding_still_running_alone() {
    let (_home, client) = device();
    let keys = client.organizations.new_keys().unwrap();
    let id = Organizations::new_note_id().unwrap();
    let note = FoundingNote {
        hub: hub_a(),
        client_id: ClientId::new("found-2").unwrap(),
        keystore_class: keys.class(),
        person_key: *keys.person(),
        device_key: *keys.device(),
        organization: None,
    };
    client
        .organizations
        .note(Note::Founding, &id, &serde_json::to_vec(&note).unwrap())
        .unwrap();
    // A copy under another id, or with another client id, names the same
    // founding by its keys.
    let copy = FoundingNote {
        client_id: ClientId::new("copied").unwrap(),
        ..note.clone()
    };
    client
        .organizations
        .note(
            Note::Founding,
            &Organizations::new_note_id().unwrap(),
            &serde_json::to_vec(&copy).unwrap(),
        )
        .unwrap();
    let hub = Scripted::sealing(done());
    // Held, as a founding running here or in another process holds it.
    let held = client
        .organizations
        .hold_note(Note::Founding, &[*keys.person(), *keys.device()])
        .unwrap();
    // Once only.
    assert!(client
        .organizations
        .hold_note(Note::Founding, &[*keys.person(), *keys.device()])
        .is_none());
    settle_foundings(&client, &hub);
    assert_eq!(noted(&client).len(), 2);
    assert!(has_key(&client, keys.person()));
    drop(held);

    // Not running, and never named by the hub: its keys go, and both notes.
    settle_foundings(&client, &hub);
    assert!(noted(&client).is_empty());
    assert!(!has_key(&client, keys.person()));
}

/// Every channel's app keeps its records in one place, each with its own
/// hub. A founding left noted at hub A is A's to settle: settled from
/// channel B, whose hub has never heard of it, it asks B nothing, forgets
/// nothing, and stays noted.
#[test]
fn a_founding_noted_at_one_hub_is_never_settled_at_another() {
    let (_home, client) = device();
    let at_a = Scripted::sealing(Err(failed()));
    *at_a.list.borrow_mut() = Err(failed());
    found(&client, &at_a, &founding(), seal_window()).unwrap_err();
    assert_eq!(noted(&client).len(), 1);
    assert_eq!(noted(&client)[0].hub, hub_a());

    // Hub B lists nothing of it (not sealed, as far as it knows) and would
    // say it does not know it.
    let at_b = Scripted::sealing(done());
    *at_b.fingerprint.borrow_mut() = Ok(hub_b());
    *at_b.delete.borrow_mut() = Err(HostingError::Hub(UNKNOWN.into()));
    settle_foundings(&client, &at_b);
    assert!(at_b.asked().is_empty(), "{:?}", at_b.asked());
    assert_eq!(noted(&client).len(), 1);
    let kept = record(&client).expect("the record stays");
    assert!(kept.joined().founded_at(&hub_a()));
    for key in at_a.keys() {
        assert!(has_key(&client, &key), "a key went");
    }

    // At A again, once A can say: sealed, it stays, and the note goes.
    *at_a.list.borrow_mut() = listed("active");
    settle_foundings(&client, &at_a);
    assert!(noted(&client).is_empty());
    assert!(record(&client).is_some());
}

/// A note naming hub B over a record founded at hub A (planted, or copied
/// between channels) undoes nothing at B: the record is A's.
#[test]
fn a_note_naming_another_hub_s_record_undoes_nothing() {
    let (_home, client) = device();
    let at_a = Scripted::sealing(done());
    let kept = found(&client, &at_a, &founding(), seal_window()).unwrap();
    let joined = kept.joined();
    let planted = FoundingNote {
        hub: hub_b(),
        client_id: ClientId::new("planted").unwrap(),
        keystore_class: joined.keystore_class.clone(),
        person_key: joined.person_key,
        device_key: joined.device_key,
        organization: Some(joined.organization.clone()),
    };
    client
        .organizations
        .note(
            Note::Founding,
            &Organizations::new_note_id().unwrap(),
            &serde_json::to_vec(&planted).unwrap(),
        )
        .unwrap();
    let at_b = Scripted::sealing(done());
    *at_b.fingerprint.borrow_mut() = Ok(hub_b());
    *at_b.list.borrow_mut() = listed("unsealed");
    settle_foundings(&client, &at_b);
    assert!(!at_b.asked().contains(&"delete".to_owned()));
    assert_eq!(noted(&client), [planted]);
    assert!(record(&client).is_some());
    assert!(has_key(&client, &joined.person_key));
}

/// A hub that can't say which it is founds nothing, and settles nothing.
#[test]
fn a_hub_that_can_t_say_which_it_is_founds_and_settles_nothing() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Err(failed()));
    *hub.list.borrow_mut() = Err(failed());
    found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert_eq!(noted(&client).len(), 1);

    *hub.fingerprint.borrow_mut() = Err(failed());
    *hub.list.borrow_mut() = listed("unsealed");
    let before = hub.asked().len();
    settle_foundings(&client, &hub);
    assert_eq!(noted(&client).len(), 1);
    assert!(matches!(
        found(&client, &hub, &founding(), seal_window()),
        Err(NotFounded::Hub(_))
    ));
    assert_eq!(hub.asked().len(), before, "nothing asked");
}

/// An answer naming another hub than the one asked is not this founding's
/// to keep: taken back out at the hub asked.
#[test]
fn a_founding_answered_as_another_hub_s_is_taken_back_out() {
    let (_home, client) = device();
    let hub = Scripted::sealing(done());
    *hub.fingerprint.borrow_mut() = Ok(hub_b());
    let failed = found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert!(matches!(failed, NotFounded::Answer));
    assert_eq!(hub.asked(), ["create", "delete"]);
    nothing_left(&client, &hub);
}

/// Deleting at this computer's hub forgets only what this device founded:
/// a membership it joined is rooted in its founder's key, never its own.
#[test]
fn a_record_this_device_joined_is_never_one_it_founded() {
    let organization = super::super::test_host::Organization::new();
    assert!(!organization.member.kept.joined().founded_here());
}

/// A planted note that swaps a record's keys names them still: nothing of
/// the record is forgotten, and the hub is asked nothing.
#[test]
fn a_note_swapping_a_record_s_keys_forgets_nothing_of_it() {
    let organization = super::super::test_host::Organization::new();
    let member = &organization.member;
    let client = DeviceClient::new(member.organizations.clone());
    let joined = member.kept.joined();
    for named in [None, Some(joined.organization.clone())] {
        let planted = FoundingNote {
            hub: hub_a(),
            client_id: ClientId::new("planted").unwrap(),
            keystore_class: joined.keystore_class.clone(),
            person_key: joined.device_key,
            device_key: joined.person_key,
            organization: named,
        };
        client
            .organizations
            .note(
                Note::Founding,
                &Organizations::new_note_id().unwrap(),
                &serde_json::to_vec(&planted).unwrap(),
            )
            .unwrap();
        let hub = Scripted::sealing(done());
        *hub.list.borrow_mut() = Ok(Vec::new());
        settle_foundings(&client, &hub);
        assert!(!hub.asked().contains(&"delete".to_owned()));
        assert!(client
            .organizations
            .find(&joined.organization)
            .unwrap()
            .is_some());
        assert!(has_key(&client, &joined.person_key));
        assert!(has_key(&client, &joined.device_key));
    }
}

/// A founding still running holds both its keys: a note naming either, in
/// either place, under any id, is left to it.
#[test]
fn a_note_naming_a_running_founding_s_key_in_either_place_is_left() {
    let (_home, client) = device();
    let keys = client.organizations.new_keys().unwrap();
    let other = super::super::keys::test_key(9);
    let held = client
        .organizations
        .hold_note(Note::Founding, &[*keys.person(), *keys.device()])
        .unwrap();
    for (person_key, device_key) in [
        (*keys.device(), *keys.person()),
        (*keys.device(), other),
        (other, *keys.person()),
    ] {
        let planted = FoundingNote {
            hub: hub_a(),
            client_id: ClientId::new("planted").unwrap(),
            keystore_class: keys.class(),
            person_key,
            device_key,
            organization: Some(OrgId::new(ORGANIZATION).unwrap()),
        };
        client
            .organizations
            .note(
                Note::Founding,
                &Organizations::new_note_id().unwrap(),
                &serde_json::to_vec(&planted).unwrap(),
            )
            .unwrap();
    }
    let hub = Scripted::sealing(done());
    *hub.list.borrow_mut() = listed("unsealed");
    settle_foundings(&client, &hub);
    assert!(hub.asked().is_empty(), "{:?}", hub.asked());
    assert_eq!(noted(&client).len(), 3);
    assert!(has_key(&client, keys.person()));
    assert!(has_key(&client, keys.device()));
    drop(held);
}

/// A note this build can't read, another channel's build's maybe, acts on
/// nothing and stays.
#[test]
fn a_note_this_build_can_t_read_stays() {
    let (_home, client) = device();
    let id = Organizations::new_note_id().unwrap();
    client
        .organizations
        .note(Note::Founding, &id, br#"{"hub":"SHA256:x","newer":true}"#)
        .unwrap();
    let hub = Scripted::sealing(done());
    settle_foundings(&client, &hub);
    assert!(hub.asked().is_empty());
    assert_eq!(client.organizations.notes(Note::Founding).len(), 1);
}

/// A note naming an organization whose record this founding did not make
/// (a founded record with another device key) goes, with nothing asked of
/// the hub and nothing forgotten.
#[test]
fn a_note_naming_another_founding_s_organization_asks_nothing() {
    let (_home, client) = device();
    let at_a = Scripted::sealing(done());
    let kept = found(&client, &at_a, &founding(), seal_window()).unwrap();
    let joined = kept.joined();
    let planted = FoundingNote {
        hub: hub_a(),
        client_id: ClientId::new("planted").unwrap(),
        keystore_class: joined.keystore_class.clone(),
        person_key: joined.person_key,
        device_key: super::super::keys::test_key(9),
        organization: Some(joined.organization.clone()),
    };
    client
        .organizations
        .note(
            Note::Founding,
            &Organizations::new_note_id().unwrap(),
            &serde_json::to_vec(&planted).unwrap(),
        )
        .unwrap();
    let hub = Scripted::sealing(done());
    *hub.list.borrow_mut() = listed("unsealed");
    settle_foundings(&client, &hub);
    assert!(!hub.asked().contains(&"delete".to_owned()));
    assert!(noted(&client).is_empty());
    assert!(record(&client).is_some());
    assert!(has_key(&client, &joined.person_key));
    assert!(has_key(&client, &joined.device_key));
}

/// Each note is judged by the hub's list as it is once its founding is
/// held, never by one read for an earlier note.
#[test]
fn each_note_is_listed_once_its_founding_is_held() {
    let (_home, client) = device();
    let mut made = Vec::new();
    for organization in ["org-one", "org-two"] {
        let keys = client.organizations.new_keys().unwrap();
        let note = FoundingNote {
            hub: hub_a(),
            client_id: ClientId::new("found-2").unwrap(),
            keystore_class: keys.class(),
            person_key: *keys.person(),
            device_key: *keys.device(),
            organization: Some(OrgId::new(organization).unwrap()),
        };
        client
            .organizations
            .note(
                Note::Founding,
                &Organizations::new_note_id().unwrap(),
                &serde_json::to_vec(&note).unwrap(),
            )
            .unwrap();
        made.push(keys);
    }
    let hub = Scripted::sealing(done());
    *hub.list.borrow_mut() = Err(failed());
    settle_foundings(&client, &hub);
    assert_eq!(hub.asked(), ["list", "list"]);
    assert_eq!(noted(&client).len(), 2);
}

/// A hold that can't take every key it asks for holds none, and leaves no
/// file of its own behind.
#[test]
fn a_hold_is_of_every_key_or_none() {
    let (home, client) = device();
    let keys = client.organizations.new_keys().unwrap();
    let held = client
        .organizations
        .hold_note(Note::Founding, &[*keys.device()])
        .unwrap();
    // The hold files under the records, wherever they are kept.
    fn holds(directory: &std::path::Path) -> usize {
        std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    holds(&path)
                } else {
                    usize::from(
                        path.extension()
                            .is_some_and(|extension| extension == "hold"),
                    )
                }
            })
            .sum()
    }
    let files = || holds(home.path());
    let before = files();
    assert_eq!(before, 1);
    assert!(client
        .organizations
        .hold_note(Note::Founding, &[*keys.person(), *keys.device()])
        .is_none());
    assert_eq!(files(), before);
    // The person key alone was let go: it can be held.
    assert!(client
        .organizations
        .hold_note(Note::Founding, &[*keys.person()])
        .is_some());
    drop(held);
}
