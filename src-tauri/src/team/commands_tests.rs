use super::super::pending::{fresh_client_id, own_client_id};
use dure_team::id::{PrincipalId, ResourceId};
use serde_json::{json, Value};

use super::super::client::quit;
use super::super::keys::KeysError;
use super::super::keystore::KeystoreError;
use super::super::record::RecordError;
use super::super::switch::Switched;
use super::super::test_host::{
    client, exactly, opens, page, refused, revoked, unreachable, Organization, TestHost, OWNER,
    THEO,
};
use super::super::watch::Waited;
use super::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn conversation() -> ResourceId {
    ResourceId::new("general").unwrap()
}

fn client_id() -> ClientId {
    ClientId::new("c-1").unwrap()
}

fn post(thread: Option<u64>, mentions: Vec<PrincipalId>) -> Command {
    Command::Post {
        conversation: conversation(),
        thread,
        body: "hello".into(),
        mentions,
        attachments: Vec::new(),
        client_id: client_id(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

fn read(document: serde_json::Value) -> Command {
    serde_json::from_value(document).unwrap()
}

#[test]
fn a_window_sends_only_what_a_person_does_in_the_channels_view() {
    // As the core lists them for the command the window sends. Once the app
    // signs it, the core adds signatures.v1 (see the bridge's send).
    assert_eq!(
        person_requires(&post(None, Vec::new())),
        Some(vec!["messages.post.v1"])
    );
    assert_eq!(
        person_requires(&post(Some(4), vec![PrincipalId::new("prn-theo").unwrap()])),
        Some(vec!["messages.post.v1", "threads.v1", "mentions.people.v1"])
    );
    for edit in [
        json!({"do": "edit", "conversation": "general", "seq": 3, "body": "hi"}),
        json!({"do": "delete", "conversation": "general", "seq": 3}),
    ] {
        assert_eq!(
            person_requires(&read(edit.clone())),
            Some(vec!["messages.post.v1"]),
            "{edit}"
        );
    }
    let signature =
        json!({"version": {"by": "mdev-theo1", "revision": 1}, "value": "00".repeat(64)});
    let head = json!({"seq": 2, "hash": "00".repeat(32)});
    for signed in [
        json!({"do": "post", "conversation": "general", "body": "hi", "mentions": [], "attachments": [],
               "clientId": "c-1", "sentAtMs": 1, "log": head, "signature": signature["value"]}),
        json!({"do": "edit", "conversation": "general", "seq": 3, "body": "hi",
               "revision": 1, "editedAtMs": 1, "log": head, "signature": signature["value"]}),
        json!({"do": "delete", "conversation": "general", "seq": 3,
               "revision": 1, "deletedAtMs": 1, "log": head, "signature": signature["value"]}),
    ] {
        let command: Command = serde_json::from_value(signed.clone()).unwrap();
        assert!(
            matches!(
                &command,
                Command::Post {
                    signed: Some(_),
                    ..
                } | Command::Edit {
                    signed: Some(_),
                    ..
                } | Command::Delete {
                    signed: Some(_),
                    ..
                }
            ),
            "{signed}"
        );
        assert_eq!(person_requires(&command), None, "{signed}");
    }
    for (document, feature) in [
        (
            json!({"do": "create_channel", "id": "plans", "name": "plans", "visibility": "private", "clientId": "c-2"}),
            "conversations.manage.v1",
        ),
        (
            json!({"do": "react", "conversation": "general", "seq": 3, "emoji": "+1", "on": true}),
            "reactions.v1",
        ),
        (
            json!({"do": "mark_read", "conversation": "general", "seq": 3}),
            "read_state.v1",
        ),
    ] {
        assert_eq!(
            person_requires(&read(document.clone())),
            Some(vec![feature]),
            "{document}"
        );
    }

    // Commands of agents' backends, of moderators and those this build does
    // not know are never a window's. (`person_requires` names every command,
    // so a new one is decided on before it compiles.)
    for document in [
        json!({"do": "moderate", "conversation": "general", "seq": 3, "name": {"principal": "prn-theo", "device": "mdev-theo", "clientId": "c-1"}}),
        json!({"do": "settle", "delivery": "d-1", "settlement": "taken"}),
        json!({"do": "something_new"}),
    ] {
        assert_eq!(person_requires(&read(document.clone())), None, "{document}");
    }
}

#[test]
fn a_post_with_files_is_not_a_windows() {
    let mut with_file = post(None, Vec::new());
    if let Command::Post { attachments, .. } = &mut with_file {
        attachments.push(serde_json::from_value(json!("f-1")).unwrap());
    }
    assert_eq!(person_requires(&with_file), None);
}

#[test]
fn a_call_names_the_commands_own_client_id_or_a_fresh_one() {
    assert_eq!(own_client_id(&post(None, Vec::new())), Some(&client_id()));
    let edit = read(json!({"do": "edit", "conversation": "general", "seq": 3, "body": "hi"}));
    assert_eq!(own_client_id(&edit), None);

    let (one, two) = (fresh_client_id().unwrap(), fresh_client_id().unwrap());
    assert_ne!(one, two);
    assert!(one.as_str().starts_with("dc-") && one.as_str().len() == 35);
}

fn failed(error: ClientError) -> TeamError {
    Failed {
        error,
        key_use: None,
    }
    .into()
}

#[test]
fn a_record_that_is_not_there_reads_as_one_that_fails_its_check() {
    let member = super::super::test_host::member();
    let device = Device {
        client: DeviceClient::new(member.organizations.clone()),
        organizations: member.organizations.clone(),
    };
    let organization = member.kept.joined().organization.as_str().to_owned();
    assert!(device.kept(&organization).is_ok());

    // Another program changed the record: it fails its check.
    let record = member
        .organizations
        .directory()
        .join(format!("{}.json", member.kept.id()));
    let text = std::fs::read_to_string(&record).unwrap();
    assert!(text.contains("prn-theo"));
    std::fs::write(&record, text.replace("prn-theo", "prn-mina")).unwrap();
    let told: Vec<String> = [organization.as_str(), "org-elsewhere", "not an id"]
        .into_iter()
        .map(|organization| serde_json::to_string(&device.kept(organization).unwrap_err()).unwrap())
        .collect();
    assert!(
        told.iter()
            .all(|one| one == r#"{"code":"team_unavailable"}"#),
        "{told:?}"
    );
}

#[test]
fn what_the_app_would_not_sign_is_told_apart_from_a_key_that_could_not() {
    assert_eq!(
        serde_json::to_value(failed(ClientError::Unsignable)).unwrap(),
        json!({ "code": "team_not_signed" })
    );
    assert_eq!(
        serde_json::to_value(failed(ClientError::NotSigned)).unwrap(),
        json!({ "code": "team_unavailable" })
    );
}

#[test]
fn whether_a_key_or_a_record_exists_is_never_told_apart() {
    let told: Vec<String> = [
        ClientError::Keys(KeysError::Keystore(KeystoreError::Missing)),
        ClientError::Keys(KeysError::Keystore(KeystoreError::Exists)),
        ClientError::Record(RecordError::Keystore(KeystoreError::Missing)),
        ClientError::Record(RecordError::Missing),
        ClientError::Record(RecordError::Tampered),
        ClientError::NotSigned,
        ClientError::Host,
    ]
    .into_iter()
    .map(|error| serde_json::to_string(&failed(error)).unwrap())
    .collect();
    assert!(
        told.iter()
            .all(|one| one == r#"{"code":"team_unavailable"}"#),
        "{told:?}"
    );
}

#[test]
fn a_refusal_reaches_a_window_as_its_typed_reason_alone() {
    let refused = failed(ClientError::Refused(json!({
        "refused": "denied",
        "why": "no_grant",
        "note": "text of the host's own",
    })));
    assert_eq!(refused.code, "team_refused");
    assert_eq!(
        serde_json::to_value(&refused).unwrap(),
        json!({ "code": "team_refused", "refusal": { "refused": "denied", "why": "no_grant" } })
    );

    // The host's own words never reach a window: a reason that is not a
    // name is left out.
    let worded = failed(ClientError::Refused(json!({
        "refused": "invalid_body",
        "why": "Too long. Visit our help page to learn more",
    })));
    assert_eq!(
        serde_json::to_value(&worded).unwrap(),
        json!({ "code": "team_refused", "refusal": { "refused": "invalid_body" } })
    );
    let limited = failed(ClientError::Refused(json!({
        "refused": "limited",
        "why": { "limit": "agent.posts", "digest": true, "untilMs": 600000 },
    })));
    assert_eq!(
        serde_json::to_value(&limited).unwrap()["refusal"]["why"]["limit"],
        json!("agent.posts")
    );

    // A window finds its sentence by the limit's name, so a limit this app
    // doesn't know is a plain limit. When it ends is still told.
    let unnamed = failed(ClientError::Refused(json!({
        "refused": "limited",
        "why": { "limit": "already_taken_down", "digest": false, "untilMs": 600000 },
    })));
    assert_eq!(
        serde_json::to_value(&unnamed).unwrap(),
        json!({
            "code": "team_refused",
            "refusal": { "refused": "limited", "why": { "digest": false, "untilMs": 600000 } },
        })
    );

    // A reason this build does not know is only that.
    let unknown = failed(ClientError::Refused(
        json!({ "refused": "something_new", "why": { "secret": 1 } }),
    ));
    let told = serde_json::to_string(&unknown).unwrap();
    assert!(!told.contains("secret"), "{told}");

    // What the count said goes along.
    let with_use: TeamError = Failed {
        error: ClientError::Hub(dure_hub_client::HubClientError::ConnectionLost),
        key_use: Some(Use::Elsewhere),
    }
    .into();
    assert_eq!(
        serde_json::to_value(&with_use).unwrap(),
        json!({ "code": "team_unreachable", "keyUse": "elsewhere" })
    );
}

#[test]
fn how_a_watch_ended_is_told_by_its_code() {
    assert_eq!(
        serde_json::to_value(TeamWatchNews::from(WatchEnd::Stopped)).unwrap(),
        json!({ "news": "ended", "code": "team_stopped" })
    );
    assert_eq!(
        serde_json::to_value(TeamWatchNews::from(WatchEnd::Refused(
            json!({ "refused": "unsupported" })
        )))
        .unwrap(),
        json!({ "news": "ended", "code": "team_refused", "refusal": { "refused": "unsupported" } })
    );
    assert_eq!(
        serde_json::to_value(TeamWatchNews::from(WatchEnd::Failed(
            ClientError::NotSigned
        )))
        .unwrap(),
        json!({ "news": "ended", "code": "team_unavailable" })
    );
    assert_eq!(
        serde_json::to_value(TeamWatchNews::Silent).unwrap(),
        json!({ "news": "silent" })
    );
}

fn org(id: &str) -> OrgId {
    OrgId::new(id).unwrap()
}

/// A moment long after the floor, so that every watch here may start.
fn now() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    start
        + RESTART_FLOOR * 1000
        + Duration::from_millis(COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst) * 2000)
}

static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn channel(told: &Arc<Mutex<Vec<String>>>, open: bool) -> Channel<TeamWatchNews> {
    let told = Arc::clone(told);
    Channel::new(move |body| {
        if !open {
            return Err(tauri::Error::WebviewNotFound);
        }
        if let tauri::ipc::InvokeResponseBody::Json(json) = body {
            told.lock().unwrap().push(json);
        }
        Ok(())
    })
}

#[test]
fn one_watch_per_organization_tells_every_page_that_asked() {
    let (_home, state) = state();
    let (main, clone) = (Arc::default(), Arc::default());
    let (main_token, shared) = state
        .subscribe(&org("org-harbor"), "main", channel(&main, true), now())
        .unwrap();
    let shared = shared.expect("the first asks for a new watch");
    // A second page joins it; it does not start another or end the first.
    let (clone_token, joined) = state
        .subscribe(&org("org-harbor"), "win-1-2", channel(&clone, true), now())
        .unwrap();
    assert!(joined.is_none());
    assert!(shared.tell(&TeamWatchNews::Silent));
    assert_eq!(main.lock().unwrap().len(), 1);
    assert_eq!(clone.lock().unwrap().len(), 1);

    // One page asks no more: the other keeps it.
    state.unsubscribe("main", "org-harbor", main_token);
    assert!(!shared.stop.stopped());
    // The last one asks no more: it ends.
    state.unsubscribe("win-1-2", "org-harbor", clone_token);
    assert!(shared.stop.stopped());
}

#[test]
fn a_page_that_loads_again_or_closes_ends_only_what_it_alone_wanted() {
    let (_home, state) = state();
    let told = Arc::default();
    let harbor = state
        .subscribe(&org("org-harbor"), "main", channel(&told, true), now())
        .unwrap()
        .1
        .unwrap();
    let cove = state
        .subscribe(&org("org-cove"), "main", channel(&told, true), now())
        .unwrap()
        .1
        .unwrap();
    assert!(state
        .subscribe(&org("org-cove"), "win-1-2", channel(&told, true), now())
        .unwrap()
        .1
        .is_none());

    state.stop_page("main");
    assert!(harbor.stop.stopped());
    assert!(!cove.stop.stopped(), "another page still wants it");

    // A page whose channel is gone is let go at the next news.
    let gone = state
        .subscribe(&org("org-bay"), "win-3-4", channel(&told, false), now())
        .unwrap()
        .1
        .unwrap();
    assert!(!gone.tell(&TeamWatchNews::Silent));

    // An ended watch is let go, and a newer one in its place is not.
    state.ended("org-harbor", &harbor);
    let newer = state
        .subscribe(&org("org-harbor"), "main", channel(&told, true), now())
        .unwrap()
        .1
        .unwrap();
    state.ended("org-harbor", &harbor);
    assert!(state
        .subscribe(&org("org-harbor"), "win-5-6", channel(&told, true), now())
        .unwrap()
        .1
        .is_none());

    state.stop_all();
    assert!(newer.stop.stopped() && cove.stop.stopped());
}

/// This computer's hub hosts again: the watches of what it hosts try at once,
/// and one of an organization hosted elsewhere waits on.
#[test]
fn only_what_this_computer_hosts_is_tried_again_at_once() {
    let (_home, state) = state();
    let told = Arc::default();
    let watch = |organization: &str| {
        state
            .subscribe(&org(organization), "main", channel(&told, true), now())
            .unwrap()
            .1
            .unwrap()
    };
    let (harbor, cove) = (watch("org-harbor"), watch("org-cove"));
    // One hosted here that no window watches is nothing to try.
    state.hosted_again(&["org-harbor".to_owned(), "org-bay".to_owned()]);
    let waits = |shared: &Shared, long| shared.stop.wait(Duration::from_millis(long), true);
    assert_eq!(waits(&harbor, 60_000), Waited::Nudged);
    assert_eq!(waits(&cove, 1), Waited::Over);
}

/// A host that takes what the person does is there: a watch that waits to try
/// it again tries now, so that a message it took shows at once. Not one it
/// refused or did not answer, nor a read mark, which the window sends by
/// itself; and not another organization's.
#[test]
fn what_a_host_takes_from_the_person_ends_the_wait_of_its_watch() {
    use super::super::test_host::listed;
    let organization = Organization::new();
    let general =
        super::super::test_host::conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, _) = listed(&organization, &general);
    let (_home, state) = state();
    *lock(&state.device) = Some(Arc::new(device(&organization, &host)));
    let told = Arc::default();
    let watch = |organization: &OrgId| {
        state
            .subscribe(organization, "main", channel(&told, true), now())
            .unwrap()
            .1
            .unwrap()
    };
    let (here, elsewhere) = (watch(organization.id()), watch(&org("org-cove")));
    let waits = |shared: &Shared| shared.stop.wait(Duration::from_millis(1), true);
    let replies = |uses, document| opens(uses, json!({ "frame": "reply", "document": document }));
    let change = |command| state.change(organization.id(), command, None, None, 5);

    // Away: the message is kept, and the watch waits on.
    host.then(unreachable());
    assert!(change(post(None, Vec::new())).is_err());
    assert_eq!(waits(&here), Waited::Over);
    // A read mark it takes.
    host.then(replies(3, json!({ "reply": "done" })));
    let mark = Command::MarkRead {
        conversation: general.id.clone(),
        seq: 1,
    };
    change(mark).unwrap();
    assert_eq!(waits(&here), Waited::Over);
    // A message it takes.
    host.then(replies(
        4,
        json!({ "reply": "posted", "seq": 1, "notDelivered": [] }),
    ));
    change(post(None, Vec::new())).unwrap();
    assert_eq!(waits(&here), Waited::Nudged);
    assert_eq!(waits(&elsewhere), Waited::Over);

    // What else a person does says itself whether the host took it.
    for (took, waited) in [(true, Waited::Nudged), (false, Waited::Over)] {
        let done = state.person_does(organization.id(), |_, _| Ok(took), |took| *took);
        assert_eq!(done, Ok(took));
        assert_eq!(waits(&here), waited);
    }
}

#[test]
fn only_the_channels_windows_reach_the_team_commands() {
    let build = include_str!("../../build.rs");
    let listed: String = build.split_whitespace().collect();
    assert!(listed.contains(
        r#".commands(&["workspaces","query","command","unsent","try_all_again","try_again","reset_memory","take_down","people","told","watch","watch_stop","hello","invite","invites","cancel_invite","waiting","admit","refuse","read_link","join","joins","confirm_match","cancel_join","dismiss_join","remove_member","leave","sign_again",])"#
    ));

    let team: serde_json::Value =
        serde_json::from_str(include_str!("../../capabilities/team.json")).unwrap();
    assert_eq!(team["windows"], json!(["main", "win-[0-9]*-[0-9]*"]));
    assert_eq!(team["permissions"], json!(["team:default"]));
    assert!(!include_str!("../../capabilities/default.json").contains("team:"));
}

#[test]
fn an_organization_has_at_most_eight_calls_under_way() {
    let (_home, state) = state();
    let harbor = org("org-harbor");
    let flights: Vec<_> = (0..MAX_IN_FLIGHT)
        .map(|_| state.take_off(&harbor).unwrap())
        .collect();
    assert_eq!(state.take_off(&harbor).err(), Some(TeamError::code(BUSY)));
    // Another organization is not held up by it.
    assert!(state.take_off(&org("org-cove")).is_ok());
    drop(flights);
    assert!(state.take_off(&harbor).is_ok());
}

#[test]
fn a_watch_is_not_started_anew_sooner_than_the_floor() {
    let (_home, state) = state();
    let told = Arc::default();
    let at = Instant::now();
    let (token, first) = state
        .subscribe(&org("org-harbor"), "main", channel(&told, true), at)
        .unwrap();
    let first = first.unwrap();
    state.unsubscribe("main", "org-harbor", token);
    assert!(first.stop.stopped());
    assert_eq!(
        state
            .subscribe(
                &org("org-harbor"),
                "main",
                channel(&told, true),
                at + RESTART_FLOOR / 2
            )
            .err(),
        Some(TeamError::code(BUSY))
    );
    assert!(state
        .subscribe(
            &org("org-harbor"),
            "main",
            channel(&told, true),
            at + RESTART_FLOOR
        )
        .unwrap()
        .1
        .is_some());
}

#[test]
fn a_command_says_nothing_the_signed_one_does_not() {
    let post = json!({
        "do": "post", "conversation": "general", "body": "hi", "mentions": [], "clientId": "c-1",
    });
    assert!(read_command(post.clone()).is_ok());

    for (key, value) in [
        // A misspelled field would be dropped, and another command signed.
        ("mention", json!(["prn-theo"])),
        ("threads", json!(4)),
        ("signedBy", json!("someone")),
        // One the written form leaves out says what it does not.
        ("thread", json!(null)),
    ] {
        let mut changed = post.clone();
        changed[key] = value;
        assert_eq!(
            read_command(changed).err(),
            Some(TeamError::code(NOT_ALLOWED)),
            "{key}"
        );
    }
}

#[test]
fn a_window_a_page_names_like_a_full_window_is_not_a_caller() {
    use crate::full_window::test_support::{self, create_window, invoke, window};

    let home = tempfile::tempdir().unwrap();
    let app = test_support::app(
        tauri::test::mock_builder().plugin(plugin_in(Root::At(home.path().to_path_buf()))),
    );
    let main = app.get_webview_window("main").unwrap();
    assert_eq!(caller(main.as_ref()), Ok("main".to_owned()));

    // Neither main nor popouts hold JS window creation permission, and even an
    // unrecorded window with a full-window-shaped label is refused by the record.
    let main_refused = create_window(&main, "win-9-9").unwrap_err();
    assert!(
        main_refused.contains("not allowed"),
        "win-9-9: {main_refused}"
    );
    let named = window(&app, "win-9-9");
    let refused = invoke(&named, "plugin:team|workspaces", json!({})).unwrap_err();
    assert!(refused.contains(NOT_ALLOWED), "win-9-9: {refused}");

    let popout = window(&app, "win-popout-desk-a");
    let creation_refused = create_window(&popout, "win-8-8").unwrap_err();
    assert!(
        creation_refused.contains("not allowed"),
        "win-8-8: {creation_refused}"
    );
    assert!(app.get_webview_window("win-8-8").is_none());

    let unrecorded = window(&app, "win-8-8");
    let refused = invoke(&unrecorded, "plugin:team|workspaces", json!({})).unwrap_err();
    assert!(refused.contains(NOT_ALLOWED), "win-8-8: {refused}");
}

fn device(organization: &Organization, host: &TestHost) -> Device {
    Device {
        client: client(&organization.member, host),
        organizations: organization.member.organizations.clone(),
    }
}

/// What makes a window ask again who is in: `contract.ts` reads this.
#[test]
fn a_window_is_told_that_the_membership_changed() {
    assert_eq!(
        shown_event(ShownEvent::Other(Event::Members)),
        json!({"event": "members"})
    );
}

/// Who is in comes from the log, read on to the host's end each time a
/// window asks: as soon as it opens, and again whenever it is told that the
/// membership changed. What the app followed before would name nobody who
/// came since.
#[test]
fn who_is_in_is_read_to_the_hosts_end_each_time_a_window_asks() {
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let device = device(&organization, &host);
    let kept = organization.member.kept.clone();
    let asked = || {
        people_now(&device, &kept).map(|told| {
            assert_eq!(told.membership_conflict, Some(false));
            let mut people: Vec<_> = told
                .people
                .into_iter()
                .map(|person| (person.principal.as_str().to_owned(), person.name))
                .collect();
            people.sort();
            people
        })
    };
    let before = asked().unwrap();
    let principals: Vec<_> = before.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(principals, [OWNER, THEO]);
    // Mina is let in by the owner's app. This one is told only that the
    // membership changed.
    let read = organization.log.len();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    host.then(opens(3, page(&organization.log[read..])));
    let after = asked().unwrap();
    assert_eq!(after.len(), 3);
    let named = after.iter().find(|(id, _)| id == "prn-mina").unwrap();
    assert_eq!(named.1.as_deref(), Some("mina"));
    // A host that is not reached then: the window keeps what it shows, and
    // asks again.
    host.then(unreachable());
    assert_eq!(asked(), Err(TeamError::unreachable()));
    host.then(opens(5, page(&[])));
    assert_eq!(asked().unwrap(), after);
}

/// A window is told when the host shows another membership than this app
/// followed, and when it does no longer; and what a host that went back
/// lost (D0 4.1 rule 4). Every reading asks for the newest entry the app
/// holds again, so an app that stays open finds it too.
#[test]
fn a_window_is_told_whether_the_host_shows_another_membership() {
    let mut organization = Organization::new();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let whole = organization.log.clone();
    let two = dure_team::identity::LogHead {
        seq: 2,
        hash: whole[1].hash(organization.id()).unwrap(),
    };
    // Another entry where Mina's is: Bob let in.
    let other = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        two,
        dure_team::identity::Change::Member {
            by: PrincipalId::new(OWNER).unwrap(),
            member: dure_team::identity::Member {
                principal: PrincipalId::new("prn-bob").unwrap(),
                person_key: dure_team::identity::PublicKey::from_bytes([9; 32]).unwrap(),
                role: dure_team::id::RoleName::new("organization.member").unwrap(),
                handle: dure_team::id::Handle::new("bob").unwrap(),
                display_name: "bob".into(),
            },
        },
    );
    let host = TestHost::new(&organization.member.organizations, []);
    let mut hellos = 0;
    let gone = std::cell::Cell::new(false);
    // Each page goes to one question, in order.
    let mut asked = |served: &[Value]| {
        for page in served {
            hellos += 1;
            host.then(opens(hellos, page.clone()));
        }
        if gone.get() {
            host.then(unreachable());
        }
        let asked = people_now(&device(&organization, &host), &organization.member.kept);
        asked.map(|told| {
            let shown = (
                told.people.len(),
                told.membership_conflict,
                told.out_of_date,
            );
            (shown, told.restored)
        })
    };
    let told = |people, conflict| Ok(((people, Some(conflict), false), None));
    assert_eq!(asked(&[page(&whole)]), told(3, false), "as it followed it");
    assert_eq!(asked(&[page(&[])]), told(3, false));
    // The app stays open and the host goes back to before Mina: it lacks her
    // entry, and its log from the first entry ends before it. The log this
    // app kept names who is in, for display only and said to be out of date
    // (the lead's ruling); the app gives the host back what it lost.
    let (shown, restored) = asked(&[exactly(page(&[])), page(&whole[..2])]).unwrap();
    assert_eq!(shown, (3, Some(true), true));
    assert!(restored.unwrap().sending);
    // It went on from there with another entry in her place: the app
    // follows that, and tells what it lost.
    let (shown, restored) = asked(&[page(&[whole[1].clone(), other.clone()])]).unwrap();
    assert_eq!(shown, (3, Some(false), false));
    let lost = restored.unwrap().lost;
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].person.handle, "mina");
    // It can't say now: nothing is told, and the window asks again.
    gone.set(true);
    assert_eq!(asked(&[]), Err(TeamError::unreachable()));
    gone.set(false);
    // It has the first copy again: the app follows it once more.
    let (shown, _) = asked(&[page(&whole[2..]), page(&whole)]).unwrap();
    assert_eq!(shown, (3, Some(false), false));
    // The app starts again while the host is back before Mina. Its first
    // question asks from the first entry, for the certificates it lacks. The
    // log it kept names who is in, out of date, and the window is told why.
    quit(&organization.member.organizations);
    let (shown, _) = asked(&[page(&whole[..2])]).unwrap();
    assert_eq!(shown, (3, Some(true), true));
    quit(&organization.member.organizations);
    let (shown, _) = asked(&[page(&whole)]).unwrap();
    assert_eq!(shown, (3, Some(false), false));
}

/// What a page's own read finds in conflict reaches every window that
/// watches: the composer closes in all of them.
#[test]
fn a_conflict_one_page_reads_is_told_to_every_page_that_watches() {
    let (_home, state) = state();
    let organization = OrgId::new("org-harbor").unwrap();
    let told: Arc<Mutex<Vec<(&str, String)>>> = Arc::default();
    for window in ["main", "win-1-2"] {
        let told = Arc::clone(&told);
        let channel = Channel::new(move |body| {
            let tauri::ipc::InvokeResponseBody::Json(news) = body else {
                panic!("not json");
            };
            told.lock().unwrap().push((window, news));
            Ok(())
        });
        state
            .subscribe(&organization, window, channel, Instant::now())
            .unwrap();
    }
    state.tell_conflicts(&organization, &[]);
    assert!(told.lock().unwrap().is_empty());
    let general = ShownConflict {
        id: ResourceId::new("general").unwrap(),
        told: None,
    };
    state.tell_conflicts(&organization, std::slice::from_ref(&general));
    let told = told.lock().unwrap();
    assert_eq!(told.len(), 2);
    for (window, news) in told.iter() {
        let news: Value = serde_json::from_str(news).unwrap();
        assert_eq!(
            news["conflicting"],
            json!([{ "id": "general" }]),
            "{window}"
        );
        assert_eq!(news["gap"], false);
    }
}

/// Nobody is never an answer: a log that does not hold from its start names
/// no one, and the window is told so rather than shown an empty workspace.
#[test]
fn who_is_in_is_never_nobody() {
    let organization = Organization::new();
    // The host leaves the first entry out: nothing after it holds.
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log[1..]))],
    );
    let told = people_now(&device(&organization, &host), &organization.member.kept);
    assert_eq!(told, Err(TeamError::code(HOST_ERROR)));
}

/// Read then, the log may show the window's person removed: it is told so.
#[test]
fn who_is_in_read_the_first_time_may_show_its_person_removed() {
    let organization = Organization::new();
    let mut log = organization.log.clone();
    log.push(organization.next(organization.removal_of(THEO, organization.theo())));
    let host = TestHost::new(&organization.member.organizations, [opens(1, page(&log))]);
    let told = people_now(&device(&organization, &host), &organization.member.kept);
    assert_eq!(told, Err(TeamError::code(REMOVED)));
}

fn revoked_call(device: &Device, organization: &Organization) -> TeamError {
    let mark = Command::MarkRead {
        conversation: conversation(),
        seq: 1,
    };
    let client_id = fresh_client_id().unwrap();
    let failed = device
        .client
        .command(
            &organization.member.kept,
            &["read_state.v1"],
            &mark,
            &client_id,
        )
        .unwrap_err();
    standing(device, &organization.member.kept, failed)
}

#[test]
fn a_window_is_told_its_person_was_removed_only_when_the_log_says_so() {
    let organization = Organization::new();
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    let host = TestHost::new(
        &organization.member.organizations,
        [
            refused(1, revoked(removal.clone(), Vec::new())),
            // The device reads the log: its person was removed there.
            refused(
                2,
                revoked(removal, {
                    let mut entries = organization.log.clone();
                    entries.push(
                        organization.next(organization.removal_of(THEO, organization.theo())),
                    );
                    entries
                }),
            ),
        ],
    );
    let told = revoked_call(&device(&organization, &host), &organization);
    assert_eq!(told, TeamError::code(REMOVED));
    assert!(organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .is_none());
}

#[test]
fn a_revoked_without_a_proof_that_holds_is_the_hosts_error() {
    let organization = Organization::new();
    // A removal Theo's own key signed.
    let forged = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        organization.removal_of(THEO, organization.theo()),
    );
    let host = TestHost::new(
        &organization.member.organizations,
        [
            refused(1, revoked(forged.clone(), Vec::new())),
            opens(2, page(&organization.log)),
        ],
    );
    let told = revoked_call(&device(&organization, &host), &organization);
    // Not told that it was removed, nor anything of the proof: the host
    // said so and the log did not. The workspace stays.
    assert_eq!(
        serde_json::to_value(&told).unwrap(),
        json!({ "code": "team_host_error", "keyUse": "own" })
    );
    assert!(organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .is_some());
}

fn hello_from_host(
    organization: &Organization,
    change: impl FnOnce(&mut Value),
) -> dure_team::host::Hello {
    let mut document = json!({
        "organization": { "id": organization.id().as_str(), "name": "Harbor" },
        "host": { "serverId": "server-1", "relay": "relay.example:443" },
        "you": { "principal": THEO, "device": "mdev-theo1", "standing": "active" },
        "log": 2,
        "features": ["members.v1", "watch.v1", "a host's own words"],
    });
    change(&mut document);
    serde_json::from_value(document).unwrap()
}

#[test]
fn a_window_is_shown_only_what_hello_says_of_this_device_in_the_contracts_words() {
    let organization = Organization::new();
    let kept = &organization.member.kept;

    let shown = TeamHello::shown(hello_from_host(&organization, |_| {}), kept).unwrap();
    assert_eq!(shown.name, "Harbor");
    assert_eq!(shown.standing, Some(Standing::Active));
    assert_eq!(shown.features, ["members.v1", "watch.v1"]);

    // That the device's person is gone is never the host's word.
    let removed = hello_from_host(&organization, |hello| {
        hello["you"]["standing"] = json!("removed")
    });
    assert_eq!(TeamHello::shown(removed, kept).unwrap().standing, None);

    for change in [
        |hello: &mut Value| hello["organization"]["id"] = json!("org-elsewhere"),
        |hello: &mut Value| hello["you"]["principal"] = json!("prn-mina"),
        |hello: &mut Value| hello["you"]["device"] = json!("mdev-other"),
        |hello: &mut Value| hello["organization"]["name"] = json!("a".repeat(81)),
        |hello: &mut Value| hello["organization"]["name"] = json!("line\nbreak"),
        |hello: &mut Value| hello["organization"]["name"] = json!(""),
    ] {
        assert_eq!(
            TeamHello::shown(hello_from_host(&organization, change), kept).err(),
            Some(TeamError::code(HOST_ERROR))
        );
    }
}

#[test]
fn a_removal_the_hosts_own_log_does_not_show_is_a_conflict_and_the_workspace_stays() {
    let organization = Organization::new();
    // Ada's removal of Theo, numbered past a gap after the device's log.
    let mut away = organization.log.clone();
    let filler =
        organization.next(organization.removal_of("prn-nobody", *organization.owner.1.device()));
    away.push(filler);
    let gap = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        dure_team::identity::LogHead {
            seq: 3,
            hash: away[2].hash(organization.id()).unwrap(),
        },
        organization.removal_of(THEO, organization.theo()),
    );
    let host = TestHost::new(
        &organization.member.organizations,
        [
            refused(1, revoked(gap, Vec::new())),
            // The device reads the log: the proof does not follow it, so the
            // host's log from its first entry; no removal there.
            opens(2, page(&organization.log)),
            opens(3, page(&organization.log)),
        ],
    );
    let told = revoked_call(&device(&organization, &host), &organization);
    assert_eq!(told, TeamError::code(CONFLICT));
    assert!(organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .is_some());
}

#[test]
fn a_stop_names_the_subscription_it_ends() {
    let (_home, state) = state();
    let told = Arc::default();
    let (older, shared) = state
        .subscribe(&org("org-harbor"), "main", channel(&told, true), now())
        .unwrap();
    let shared = shared.unwrap();
    // The page asks again; its first stop arrives after that.
    let (newer, _) = state
        .subscribe(&org("org-harbor"), "main", channel(&told, true), now())
        .unwrap();
    assert_ne!(older, newer);
    state.unsubscribe("main", "org-harbor", older);
    assert!(!shared.stop.stopped(), "an older stop ends nothing");
    state.unsubscribe("main", "org-harbor", newer);
    assert!(shared.stop.stopped());
}

#[test]
fn only_the_page_that_is_there_now_subscribes() {
    let (_home, state) = state();
    let told = Arc::default();
    let page_now = |_: &str| Some(7);
    // A page that has since loaded again.
    assert_eq!(
        state
            .subscribe_page(
                &org("org-harbor"),
                "main",
                6,
                channel(&told, true),
                now(),
                page_now
            )
            .err(),
        Some(TeamError::code(NOT_ALLOWED))
    );
    let (_, shared) = state
        .subscribe_page(
            &org("org-harbor"),
            "main",
            7,
            channel(&told, true),
            now(),
            page_now,
        )
        .unwrap();
    assert!(shared.is_some());

    // The page loads again while it subscribes: nothing of it stays.
    let generation = std::cell::Cell::new(3);
    let reloading = |_: &str| {
        let now = generation.get();
        generation.set(now + 1);
        Some(now)
    };
    assert_eq!(
        state
            .subscribe_page(
                &org("org-cove"),
                "main",
                3,
                channel(&told, true),
                now(),
                reloading
            )
            .err(),
        Some(TeamError::code(NOT_ALLOWED))
    );
    let (_, again) = state
        .subscribe_page(
            &org("org-cove"),
            "main",
            9,
            channel(&told, true),
            now(),
            |_: &str| Some(9),
        )
        .unwrap();
    assert!(again.is_some(), "the reloading page left no watch behind");
}

#[test]
fn a_window_reads_conversations_their_messages_and_what_it_may_do_and_nothing_else() {
    let read = |document: Value| read_query(document).map(|query| person_reads(&query));
    assert_eq!(
        read(json!({ "read": "conversations", "limit": 50 })),
        Ok(true)
    );
    assert_eq!(
        read(
            json!({ "read": "timeline", "conversation": "general", "range": "latest", "limit": 50 })
        ),
        Ok(true)
    );
    assert_eq!(
        read(json!({
            "read": "thread", "conversation": "general", "root": 4,
            "range": { "before": 9 }, "limit": 50
        })),
        Ok(true)
    );
    // A conversation's messages with their replies.
    assert_eq!(
        read(
            json!({ "read": "messages", "conversation": "general", "range": { "after": 3 }, "limit": 50 })
        ),
        Ok(true)
    );
    assert_eq!(
        read(json!({
            "read": "granted",
            "resource": { "scope": { "in": "organization", "id": "org-harbor" },
                          "kind": "organization", "id": "org-harbor" }
        })),
        Ok(true)
    );
    assert_eq!(
        read(json!({
            "read": "channel_members", "conversation": "general", "after": "prn-mina", "limit": 50
        })),
        Ok(true)
    );
    // A search mixes conversations; the rest is the app's own or a host's.
    for document in [
        json!({ "read": "search", "text": "x", "limit": 5 }),
        json!({ "read": "members", "after": 0, "limit": 5 }),
        json!({ "read": "watch", "after": 0, "limit": 5 }),
        json!({ "read": "hello" }),
        json!({ "read": "notifications" }),
        json!({ "read": "audit", "after": 0, "limit": 5 }),
        json!({ "read": "pending_joins", "limit": 5 }),
        json!({ "read": "attachment", "conversation": "general", "seq": 3, "attachment": "f-1" }),
        json!({ "read": "timeline", "conversation": "general", "range": "around", "limit": 5 }),
        json!({ "read": "timeline", "conversation": "general", "range": { "around": 3 }, "limit": 5 }),
        json!({ "read": "messages", "conversation": "general", "range": "around", "limit": 5 }),
        json!({ "read": "something_newer" }),
    ] {
        // Refused as it is read, or read and not allowed.
        assert_ne!(read(document.clone()), Ok(true), "{document}");
    }
    // A field the contract does not know is refused, not dropped.
    assert_eq!(
        read(json!({ "read": "conversations", "limit": 50, "as": "prn-ada" })),
        Err(TeamError::code(NOT_ALLOWED))
    );
}

#[test]
fn a_window_gets_no_signature_or_device_and_whose_word_each_message_is() {
    let organization = Organization::new();
    use super::super::test_host::{agents, signed};
    let general =
        super::super::test_host::conversation(dure_team::conversation::ConversationKind::Channel);
    let posted = signed(
        &organization,
        &general,
        organization.head(),
        1,
        "hello",
        None,
    );
    let mut agents = agents(&general, 2, "on it");
    agents.choices = vec!["The host's words".into()];
    let author = dure_team::identity::PersonRef {
        principal: posted.author.clone(),
        person_key: *organization.member.keys.person(),
    };
    let read = MessagesRead {
        agent_deliveries: vec![dure_team::host::AgentDelivery {
            seq: 1,
            previously_taken: true,
            retraction_taken: None,
        }],
        place: general.clone(),
        root: Some(super::super::reading::RootShown::Unverified {
            seq: 4,
            author: PrincipalId::new("prn-ada").unwrap(),
        }),
        checked: super::super::messages::Checked {
            shown: vec![
                Shown::Signed {
                    message: posted.clone(),
                    author,
                },
                Shown::Agent {
                    message: agents.clone(),
                },
            ],
            dropped: 2,
            conflict: true,
            key_use: None,
            place_conflict: true,
            memory_broken: true,
            missing: Some(7),
        },
        more: false,
        following: Some(true),
    };
    let written = serde_json::to_value(ShownAnswer::Messages(read.into())).unwrap();
    // Each message as the contract writes it, without what was checked.
    let as_shown = |message: &dure_team::conversation::Message, shown_as: &str| {
        let mut written = serde_json::to_value(dure_team::conversation::Message {
            signed: None,
            device: None,
            choices: Vec::new(),
            ..message.clone()
        })
        .unwrap();
        written["shownAs"] = json!(shown_as);
        written
    };
    assert_eq!(
        written["with"]["messages"],
        json!([as_shown(&posted, "signed"), as_shown(&agents, "agent")])
    );
    assert_eq!(written["answer"], "messages");
    let with = &written["with"];
    assert_eq!(
        with["agentDeliveries"],
        json!([{"seq": 1, "previouslyTaken": true}])
    );
    assert_eq!(with["messages"][0]["shownAs"], "signed");
    assert_eq!(with["messages"][0]["body"], "hello");
    assert_eq!(with["messages"][1]["shownAs"], "agent");
    let signed_as = serde_json::to_value(posted.signed.as_ref().unwrap()).unwrap();
    for message in with["messages"].as_array().unwrap() {
        for field in signed_as
            .as_object()
            .unwrap()
            .keys()
            .chain(["device".into()].iter())
        {
            assert!(message.get(field).is_none(), "{field} reached the window");
        }
    }
    assert_eq!(with["dropped"], 2);
    assert_eq!(with["membershipConflict"], true);
    assert_eq!(with["placeConflict"], true);
    assert_eq!(with["missing"], 7);
    assert_eq!(with["memoryBroken"], true);
    // The place it was checked in, and the root its replies were checked
    // under.
    assert_eq!(
        with["place"],
        json!({ "id": "general", "kind": "channel", "visibility": "open" })
    );
    assert_eq!(
        with["root"],
        json!({ "seq": 4, "author": "prn-ada", "shownAs": "unverified" })
    );
    assert_eq!(with["following"], true);
    assert_eq!(with["more"], false);
}

#[test]
fn the_bridge_sends_what_the_app_signed_and_looks_in_a_thread_only_for_a_change() {
    use super::super::test_host::listed;
    let organization = Organization::new();
    let general =
        super::super::test_host::conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, _) = listed(&organization, &general);
    let device = device(&organization, &host);
    let kept = &organization.member.kept;
    let posted = post(None, Vec::new());
    host.then(opens(
        3,
        json!({ "frame": "reply", "document": { "reply": "posted", "seq": 1, "notDelivered": [] } }),
    ));
    let sent = send(&device, kept, posted.clone(), None, None, 5).unwrap();
    assert_eq!(sent.key_use, KeyUse::Own);
    let frame: Value = serde_json::from_slice(&host.seen().last().unwrap().frames[0]).unwrap();
    assert_eq!(frame["document"]["do"], "post");
    assert_eq!(frame["document"]["sentAtMs"], 5);
    assert!(frame["document"]["signature"].is_string());
    // It relies on signatures, as the core says of it signed.
    assert!(frame["requires"]
        .as_array()
        .unwrap()
        .contains(&json!("signatures.v1")));
    assert!(frame["document"]["log"].is_object());

    // A thread is looked in only for an edit or a deletion.
    let calls = host.seen().len();
    assert_eq!(
        send(&device, kept, posted, Some(4), None, 5),
        Err(TeamError::code(NOT_ALLOWED))
    );
    assert_eq!(host.seen().len(), calls);

    // What the app does not sign never goes.
    let mut elsewhere = post(None, Vec::new());
    if let Command::Post {
        conversation,
        client_id,
        ..
    } = &mut elsewhere
    {
        *conversation = ResourceId::new("design").unwrap();
        *client_id = ClientId::new("c-elsewhere").unwrap();
    }
    let told = send(&device, kept, elsewhere, None, None, 5).unwrap_err();
    assert_eq!(told.code, UNKNOWN_CONVERSATION);
    assert_eq!(host.seen().len(), 0, "nothing more was asked");
}

#[test]
fn a_window_is_told_a_watch_page_as_this_app_checked_it() {
    use super::super::test_host::{agents, conversation, listed, signed};
    use dure_team::host::Event;
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let posted = signed(
        &organization,
        &general,
        organization.head(),
        1,
        "hello",
        None,
    );
    let mut changed = posted.clone();
    changed.body = "changed".into();
    let agents = agents(&general, 2, "on it");
    host.then(opens(3, super::super::test_host::page(&[])));
    let page = WatchedPage {
        gap: false,
        events: vec![
            Event::Posted(posted.clone()),
            Event::Edited(changed),
            Event::Left {
                conversation: general.id.clone(),
                principal: PrincipalId::new("prn-ada").unwrap(),
            },
            Event::Posted(agents),
        ],
        more: true,
        unread: 0,
    };
    let PageShown::News(news) = show_page(&client, kept, page, &WatchStop::default(), &mut false)
    else {
        panic!("not removed");
    };
    let written = serde_json::to_value(&news).unwrap();
    assert_eq!(written.as_array().unwrap().len(), 1, "{written}");
    let watched = &written[0];
    assert_eq!(watched["news"], "watched");
    assert_eq!(watched["gap"], false);
    assert_eq!(watched["more"], true);
    assert_eq!(watched["dropped"], 1);
    let events = watched["events"].as_array().unwrap();
    assert_eq!(events[0]["event"], "posted");
    assert_eq!(events[0]["shownAs"], "signed");
    assert_eq!(events[0]["body"], "hello");
    let signed_as = serde_json::to_value(posted.signed.as_ref().unwrap()).unwrap();
    for field in signed_as
        .as_object()
        .unwrap()
        .keys()
        .chain(["device".into()].iter())
    {
        assert!(events[0].get(field).is_none(), "{field} reached the window");
    }
    assert_eq!(
        events[1],
        json!({ "event": "left", "conversation": "general", "principal": "prn-ada" })
    );
    assert_eq!(events[2]["event"], "posted");
    assert_eq!(events[2]["shownAs"], "agent");
}

#[test]
fn a_watch_page_that_finds_this_device_removed_ends_the_watch() {
    use super::super::test_host::{agents, conversation, listed};
    use dure_team::host::Event;
    let mut organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    // An agent's message has the log read on: Theo was removed there.
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    organization.log.push(removal.clone());
    host.then(opens(3, super::super::test_host::page(&[removal])));
    let page = WatchedPage {
        gap: false,
        events: vec![Event::Posted(agents(&general, 1, "on it"))],
        more: false,
        unread: 0,
    };
    assert!(matches!(
        show_page(
            &client,
            &organization.member.kept,
            page,
            &WatchStop::default(),
            &mut false
        ),
        PageShown::Removed
    ));
}

#[test]
fn a_watch_page_that_could_not_be_checked_is_an_empty_gap_and_the_watch_goes_on() {
    use super::super::test_host::{conversation, listed, signed};
    use dure_team::host::Event;
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let root = signed(&organization, &general, organization.head(), 4, "q", None);
    let posted = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "a",
        Some(&root),
    );
    // The reply's root is refused.
    host.then(refused(
        3,
        json!({ "refused": "busy", "why": { "retryAfterMs": 5 } }),
    ));
    let page = WatchedPage {
        gap: false,
        events: vec![Event::Posted(posted)],
        more: true,
        unread: 2,
    };
    let PageShown::News(news) = show_page(
        &client,
        &organization.member.kept,
        page,
        &WatchStop::default(),
        &mut false,
    ) else {
        panic!("a page that could not be checked ends nothing");
    };
    assert_eq!(
        news,
        [TeamWatchNews::Watched {
            gap: true,
            events: Vec::new(),
            more: true,
            dropped: 2,
            membership_conflict: false,
            conflicting: Vec::new(),
            missing: Vec::new(),
            memory_broken: false,
        }]
    );
}

/// A team state whose records are in a directory of its own.
fn state() -> (tempfile::TempDir, TeamState) {
    let home = tempfile::tempdir().unwrap();
    let state = TeamState::new(Root::At(home.path().to_path_buf()), Arc::new(|_| false));
    (home, state)
}

#[test]
fn the_plugin_keeps_its_records_and_tidies_only_where_it_is_told() {
    use crate::full_window::test_support;
    let home = tempfile::tempdir().unwrap();
    let app = test_support::app(
        tauri::test::mock_builder().plugin(plugin_in(Root::At(home.path().to_path_buf()))),
    );
    let device = app.state::<TeamState>().device().unwrap();
    assert!(device.organizations.directory().starts_with(home.path()));
    // Where no record was ever kept, tidying at start made nothing.
    assert!(!device.organizations.directory().exists());
}

/// Turned off, every watch a window asked for ends, and one asked for later
/// opens no connection. Said again, it changes nothing.
#[test]
fn turning_team_chat_off_ends_every_watch() {
    use crate::full_window::test_support;
    let home = tempfile::tempdir().unwrap();
    let app = test_support::app(
        tauri::test::mock_builder().plugin(plugin_in(Root::At(home.path().to_path_buf()))),
    );
    let handle = app.handle();
    let state = app.state::<TeamState>();
    assert!(!state.switch.is_on(), "nobody said it is on");
    turned(handle, true);
    assert!(state.switch.is_on());

    let harbor = OrgId::new("org-harbor").unwrap();
    let watched = || {
        let channel = Channel::new(|_| Ok(()));
        let (_, started) = state
            .subscribe(&harbor, "main", channel, Instant::now())
            .unwrap();
        started.expect("a watch to start")
    };
    let watch = watched();
    turned(handle, true);
    assert!(!watch.stop.stopped(), "said again, it changes nothing");
    turned(handle, false);
    assert!(watch.stop.stopped());
    assert!(lock(&state.watches).is_empty());
    assert!(!state.switch.is_on());
}

/// What waited for a host stays here while team chat is off, and goes on by
/// itself once it is on: a leave that had no answer.
#[test]
fn turned_on_again_a_leave_that_waited_goes_on() {
    use super::super::test_host::lost;
    use crate::full_window::test_support;
    let home = tempfile::tempdir().unwrap();
    let app = test_support::app(
        tauri::test::mock_builder().plugin(plugin_in(Root::At(home.path().to_path_buf()))),
    );
    let handle = app.handle();
    let state = app.state::<TeamState>();
    let organization = Organization::new();
    let organizations = organization.member.organizations.clone();
    let host = TestHost::new(
        &organizations,
        [
            opens(1, page(&organization.log)),
            opens(2, page(&[])),
            lost(),
        ],
    );
    let client = DeviceClient::with_calls(
        organizations.clone(),
        Box::new(Switched::new(host.clone(), state.switch.clone())),
    );
    *lock(&state.device) = Some(Arc::new(Device {
        organizations: organizations.clone(),
        client,
    }));
    let device = state.device().unwrap();
    let kept = &organization.member.kept;
    state.switch.turn(true);
    device.client.follow(kept).unwrap();
    device.client.leave(kept, 7, &client_id()).unwrap_err();
    assert_eq!(host.seen().len(), 3);

    turned(handle, false);
    device.client.settle_leaves();
    assert!(host.seen().is_empty(), "a host was asked while it was off");
    assert!(organizations.find(organization.id()).unwrap().is_some());

    host.then(lost());
    turned(handle, true);
    let deadline = Instant::now() + Duration::from_secs(10);
    while host.seen().is_empty() {
        assert!(Instant::now() < deadline, "the leave did not go on");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_window_asks_only_of_the_organization_it_names() {
    let granted = |organization: &str| {
        read_query(json!({
            "read": "granted",
            "resource": { "scope": { "in": "organization", "id": organization },
                          "kind": "organization", "id": organization }
        }))
        .unwrap()
    };
    let here = OrgId::new("org-harbor").unwrap();
    assert!(only_here(&granted("org-harbor"), &here));
    assert!(!only_here(&granted("org-cove"), &here));
}

#[test]
fn a_conversation_s_name_reaches_a_window_only_when_it_may_show() {
    use super::super::test_host::conversation;
    let listed = |name: &str| Listed {
        conversation: dure_team::conversation::Conversation {
            name: Some(name.into()),
            ..conversation(dure_team::conversation::ConversationKind::Channel)
        },
        last_read_seq: 0,
        unread: 0,
        mentions: 0,
        notifications: None,
        retention: None,
    };
    assert_eq!(
        named(listed("plans")).conversation.name.as_deref(),
        Some("plans")
    );
    for name in [
        "plans\u{202E}snalp",
        "two\nlines",
        "\u{200B}",
        &"x".repeat(81),
    ] {
        assert_eq!(named(listed(name)).conversation.name, None, "{name:?}");
    }
}

/// Which conversations the host lists as another place, so that a window can say
/// so in the one it concerns.
#[test]
fn a_window_is_told_which_conversations_the_host_lists_otherwise() {
    use super::super::test_host::conversation;
    let listing = |conflicting: Vec<Conflicting>| {
        serde_json::to_value(ShownAnswer::Conversations {
            items: Vec::new(),
            next: None,
            dropped: 0,
            conflicting: conflicting.into_iter().map(Into::into).collect(),
            unchecked: Vec::new(),
            unasked: 0,
        })
        .unwrap()
    };
    // As the host lists it now, so that a window sees it change again; only
    // its id where the host said nothing of it.
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let id = general.id.clone();
    let told = Conflicting {
        id: id.clone(),
        told: Some(general),
    };
    let untold = Conflicting { id, told: None };
    assert_eq!(
        listing(vec![told, untold])["with"],
        json!({ "items": [], "conflicting": [
            { "id": "general",
              "told": { "id": "general", "kind": "channel", "visibility": "open" } },
            { "id": "general" },
        ] })
    );
    assert_eq!(listing(Vec::new())["with"], json!({ "items": [] }));
}

#[test]
fn the_bridge_takes_a_target_only_for_an_edit_or_a_deletion_and_needs_one_there() {
    use super::super::test_host::listed;
    let organization = Organization::new();
    let general =
        super::super::test_host::conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, _) = listed(&organization, &general);
    let device = device(&organization, &host);
    let kept = &organization.member.kept;
    let target = Target {
        author: PrincipalId::new("prn-theo").unwrap(),
        client_id: client_id(),
    };
    let edit = read(json!({"do": "edit", "conversation": "general", "seq": 3, "body": "hi"}));
    // An edit without a target, a post with one, and a reply without its
    // root's name.
    for (command, target) in [
        (edit.clone(), None),
        (post(None, Vec::new()), Some(&target)),
        (post(Some(4), Vec::new()), None),
    ] {
        assert_eq!(
            send(&device, kept, command, None, target, 5),
            Err(TeamError::code(NOT_ALLOWED))
        );
    }
    // Strictly read, as the window sends it.
    assert!(serde_json::from_value::<Target>(
        json!({ "author": "prn-theo", "clientId": "c-1", "seq": 3 })
    )
    .is_err());
}

#[test]
fn a_watch_page_s_conversation_reaches_a_window_with_only_a_name_it_may_show() {
    use super::super::test_host::{conversation, listed};
    use dure_team::host::Event;
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let mut renamed = general.clone();
    renamed.name = Some("plans\u{202E}snalp".into());
    // The same id as another place: the app keeps what it held.
    let mut now_a_dm = conversation(dure_team::conversation::ConversationKind::Dm);
    now_a_dm.id = general.id.clone();
    let shown_as_place = |conversation: &dure_team::conversation::Conversation| {
        serde_json::to_value(shown_place(conversation.clone())).unwrap()
    };
    let page = WatchedPage {
        gap: false,
        events: vec![
            Event::Conversation(renamed),
            Event::Conversation(now_a_dm.clone()),
        ],
        more: false,
        unread: 0,
    };
    let PageShown::News(news) = show_page(
        &client,
        &organization.member.kept,
        page,
        &WatchStop::default(),
        &mut false,
    ) else {
        panic!("not removed");
    };
    let written = serde_json::to_value(&news).unwrap();
    assert!(written[0]["events"][0].get("name").is_none(), "{written}");
    // The conversation told as another place reaches no window.
    assert_eq!(
        written[0]["events"].as_array().unwrap().len(),
        1,
        "{written}"
    );
    assert_eq!(
        written[0]["conflicting"],
        json!([{ "id": "general",
                 "told": shown_as_place(&now_a_dm) }])
    );
    assert!(written[0].get("membershipConflict").is_none());
}

#[test]
fn a_window_is_told_a_watched_reply_with_its_root_and_place() {
    use super::super::test_host::{conversation, listed, signed};
    use dure_team::host::Event;
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let root = signed(&organization, &general, organization.head(), 4, "q", None);
    let reply = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "a",
        Some(&root),
    );
    host.then(opens(
        3,
        json!({ "frame": "answer", "document": serde_json::to_value(
            dure_team::host::Answer::Messages(dure_team::host::MessagePage {
                messages: vec![root],
                receipts: Vec::new(),
                agent_deliveries: Vec::new(),
                progress: None,
                more: false,
                following: None,
            })
        ).unwrap() }),
    ));
    let page = WatchedPage {
        gap: false,
        events: vec![Event::Posted(reply)],
        more: false,
        unread: 0,
    };
    let PageShown::News(news) = show_page(
        &client,
        &organization.member.kept,
        page,
        &WatchStop::default(),
        &mut false,
    ) else {
        panic!("not removed");
    };
    let written = serde_json::to_value(&news).unwrap();
    let event = &written[0]["events"][0];
    assert_eq!(
        event["place"],
        json!({ "id": "general", "kind": "channel", "visibility": "open" })
    );
    assert_eq!(event["root"]["body"], "q");
    assert_eq!(event["root"]["shownAs"], "signed");
}

#[test]
fn a_window_is_told_what_is_not_sent_yet_and_why() {
    let not_sent = failed(ClientError::NotSent(Box::new(ClientError::Hub(
        dure_hub_client::HubClientError::ConnectionLost,
    ))));
    assert_eq!(
        (not_sent.code, not_sent.because),
        (NOT_SENT, Some(UNREACHABLE))
    );
    let full = failed(ClientError::TooManyUnsent(256));
    assert_eq!((full.code, full.unsent), (TOO_MANY_UNSENT, Some(256)));
    assert_eq!(failed(ClientError::ClientIdUsed).code, CLIENT_ID_USED);
    assert_eq!(failed(ClientError::UnsentBroken).code, UNSENT_BROKEN);
    let written = serde_json::to_value(&not_sent).unwrap();
    assert_eq!(
        written,
        json!({ "code": "team_not_sent", "because": "team_unreachable" })
    );
}

#[test]
fn a_window_is_shown_a_change_not_sent_yet_by_what_the_person_wrote() {
    use super::super::test_host::{conversation, listed};
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    host.then(super::super::test_host::Step {
        signs: true,
        opened: super::super::test_host::open(3),
        ended: Err(dure_hub_client::HubClientError::ConnectionLost),
    });
    let device = Device {
        client,
        organizations: organization.member.organizations.clone(),
    };
    let told = send(&device, kept, post(None, Vec::new()), None, None, 5).unwrap_err();
    assert_eq!(told.code, NOT_SENT);
    let all = device.client.all_unsent(kept).unwrap();
    let shown: Vec<TeamUnsent> = all.into_iter().filter_map(shown_unsent).collect();
    let written = serde_json::to_value(&shown).unwrap();
    assert_eq!(written[0]["change"], "post");
    assert_eq!(written[0]["message"], client_id().as_str());
    assert_eq!(written[0]["revision"], 0);
    assert!(written[0].get("signature").is_none() && written[0].get("frame").is_none());
}

#[test]
fn a_watch_page_that_could_not_be_checked_makes_the_next_one_start_a_new_run() {
    use super::super::test_host::{conversation, listed, signed};
    use dure_team::host::Event;
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let page = |seq| WatchedPage {
        gap: false,
        events: vec![Event::Posted(signed(
            &organization,
            &general,
            head,
            seq,
            "x",
            None,
        ))],
        more: false,
        unread: 0,
    };
    let run = || {
        let organizations = &organization.member.organizations;
        let super::super::record::HeldRead::Held { base, lessons, .. } = organizations
            .read_chain(kept, super::super::record::Chain::Held)
            .unwrap()
        else {
            panic!("tampered");
        };
        let held: serde_json::Value =
            serde_json::from_str(base.as_deref().unwrap_or("{}")).unwrap();
        let from_lessons = lessons
            .iter()
            .filter_map(|lesson| serde_json::from_str::<serde_json::Value>(lesson).ok())
            .filter_map(|lesson| lesson["watchRun"].as_u64())
            .next_back();
        from_lessons.or(held["watchRun"].as_u64()).unwrap_or(0)
    };
    let mut owed = false;
    show_page(&client, kept, page(1), &WatchStop::default(), &mut owed);
    let before = run();
    // A page whose check fails: the memory's files cannot be written.
    let journal = organization
        .member
        .organizations
        .directory()
        .join(format!("{}.journal", kept.id()));
    let kept_bytes = std::fs::read(&journal).unwrap();
    std::fs::remove_file(&journal).unwrap();
    std::fs::create_dir(&journal).unwrap();
    show_page(&client, kept, page(2), &WatchStop::default(), &mut owed);
    assert!(owed);
    std::fs::remove_dir(&journal).unwrap();
    std::fs::write(&journal, kept_bytes).unwrap();
    // The next, with no gap of its own, starts a new run.
    show_page(&client, kept, page(3), &WatchStop::default(), &mut owed);
    assert!(!owed);
    assert_eq!(run(), before + 1);
}

#[test]
fn a_window_is_told_why_a_change_it_manages_was_not_made() {
    use dure_team::identity::{InvalidEntry, NoAuthority};
    let told = |error| TeamError::from(Failed::from(ClientError::Management(error)));
    let cancelled = told(NotManaged::Presence(PresenceError::Cancelled));
    assert_eq!(
        (cancelled.code, cancelled.because),
        (NOT_CONFIRMED, Some("cancelled"))
    );
    let not_an_owner = told(NotManaged::Log(InvalidEntry::NoAuthority(
        NoAuthority::NotAnOwner,
    )));
    assert_eq!(not_an_owner.code, NOT_AN_OWNER);
    assert_eq!(told(NotManaged::UnknownAuthor).code, NOT_SIGNED);
}

#[test]
fn a_window_is_shown_a_person_by_a_name_it_can_read_or_by_their_handle() {
    use dure_team::id::{Handle, RoleName};
    let person = |name: &str| super::super::membership::Person {
        member: dure_team::identity::Member {
            principal: PrincipalId::new("prn-mina").unwrap(),
            person_key: Organization::new().theo(),
            role: RoleName::new("organization.member").unwrap(),
            handle: Handle::new("mina").unwrap(),
            display_name: name.into(),
        },
        gone: false,
    };
    let shown = serde_json::to_value(TeamPerson::of(person("Mina Park"))).unwrap();
    assert_eq!(
        shown,
        json!({ "principal": "prn-mina", "name": "Mina Park", "handle": "mina", "role": "organization.member" })
    );
    // A name that hides what it holds is not shown: the window has the handle.
    let hidden = TeamPerson::of(person("Mina\u{200b}"));
    assert_eq!(hidden.name, None);
}

#[test]
fn a_window_is_told_whether_the_system_will_ask_the_person() {
    let organization = Organization::new();
    let shown = TeamWorkspace::of(organization.member.kept.joined());
    // A test root's keys are a plain file: the window's confirm is all.
    assert!(!shown.prompts);
    let told = serde_json::to_value(&shown).unwrap();
    assert_eq!(told["prompts"], json!(false));
    // Yet it manages: a test root's keys sign as a bound device's would.
    assert_eq!(told["manages"], json!(true));
    assert_eq!(told["untoldUses"], json!(0));
}

/// Forgetting here asks the host once more, then the person, by the
/// workspace's name, and forgets only while this device may: a host that
/// answers the try, a cancel, and a host that answered while the person was
/// asked each keep it.
#[test]
fn a_workspace_is_forgotten_here_only_while_it_may_be_and_once_confirmed() {
    use super::super::presence::Action;
    use super::super::test_host::{answers, failing, following, page};
    use dure_hub_client::HubClientError;
    const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let hub = &HubIdentities {
        current: Some(kept.joined().host.fingerprint.clone()),
        retired: Vec::new(),
    };
    let still_kept = |device: &Device| {
        device
            .organizations
            .list()
            .unwrap()
            .into_iter()
            .filter_map(Result::ok)
            .any(|each| each.id() == kept.id())
    };
    // Its host has not been silent: nobody, and no host, is asked.
    let device = Device {
        client,
        organizations: organization.member.organizations.clone(),
    };
    host.seen();
    let told = forget_kept(&device, kept, hub, |_, _| panic!("nobody is asked")).unwrap_err();
    assert_eq!(told.code, NOT_ALLOWED);
    assert!(host.seen().is_empty());
    // Silent since a week ago, as the record keeps it, after a restart.
    let week_ago = || {
        organization
            .member
            .organizations
            .update_progress(kept, |progress| {
                progress.silent_since = Some(super::super::now_ms() - WEEK);
            })
            .unwrap();
        super::super::client::quit(&organization.member.organizations);
        Device {
            client: super::super::test_host::client(&organization.member, &host),
            organizations: organization.member.organizations.clone(),
        }
    };
    // The host answers the try: its silence is dropped, nobody is asked.
    let device = week_ago();
    host.then(answers(2));
    let told = forget_kept(&device, kept, hub, |_, _| panic!("nobody is asked")).unwrap_err();
    assert_eq!(told.code, NOT_ALLOWED);
    assert_eq!(device.client.silence(kept), Default::default());
    // Still silent at the try, then cancelled: kept.
    let device = week_ago();
    host.then(failing(HubClientError::Silent));
    let told = forget_kept(&device, kept, hub, |_, request| {
        assert!(matches!(request.action, Action::Forget));
        assert_eq!(request.workspace, "Harbor");
        Err(PresenceError::Cancelled)
    })
    .unwrap_err();
    assert_eq!(
        (told.code, told.because),
        (NOT_CONFIRMED, Some("cancelled"))
    );
    assert!(still_kept(&device));
    // The host answers while the person is asked: kept.
    host.then(failing(HubClientError::Silent));
    let told = forget_kept(&device, kept, hub, |_, _| {
        host.then(super::super::test_host::opens(3, page(&[])));
        device.client.follow(kept).unwrap();
        Ok(())
    })
    .unwrap_err();
    assert_eq!(told.code, NOT_ALLOWED);
    assert!(still_kept(&device));
    // Silent at the try, and confirmed: forgotten, with nothing sent (the
    // try went no further than the host's silence).
    let device = week_ago();
    host.then(failing(HubClientError::Silent));
    host.seen();
    forget_kept(&device, kept, hub, |_, _| Ok(())).unwrap();
    assert!(!still_kept(&device));
    assert!(host.seen().is_empty());
}

/// A workspace this device founded at another channel's hub identity, read
/// from this home, is never this computer's to forget: it is neither
/// offered nor forgotten, and nobody is asked. One founded at an identity
/// this home set aside is offered at once.
#[test]
fn a_founding_at_another_channel_s_hub_is_neither_offered_nor_forgotten_here() {
    let organization = Organization::new();
    let (_host, client) = super::super::test_host::following(&organization);
    let device = Device {
        client,
        organizations: organization.member.organizations.clone(),
    };
    let mut founded = organization.member.kept.joined().clone();
    founded.organization = OrgId::new("org-dock").unwrap();
    founded.root_key = founded.person_key;
    let other_channel = format!("SHA256:{}", "B".repeat(43));
    founded.host.fingerprint = other_channel.clone();
    let kept = device.organizations.add(founded).unwrap();
    let this_hub = HubIdentities {
        current: Some(format!("SHA256:{}", "C".repeat(43))),
        retired: vec![format!("SHA256:{}", "D".repeat(43))],
    };
    let offered = |hub: &HubIdentities| {
        forgettable_in(&device, hub)
            .unwrap()
            .into_iter()
            .map(|each| each.organization)
            .collect::<Vec<_>>()
    };
    assert!(offered(&this_hub).is_empty());
    let told =
        forget_kept(&device, &kept, &this_hub, |_, _| panic!("nobody is asked")).unwrap_err();
    assert_eq!(told.code, NOT_ALLOWED);
    assert!(device
        .organizations
        .find(&OrgId::new("org-dock").unwrap())
        .unwrap()
        .is_some());
    // Had this home hosted it before it started over: offered at once.
    let started_over = HubIdentities {
        retired: vec![other_channel],
        ..this_hub
    };
    assert_eq!(offered(&started_over), ["org-dock"]);
}

/// A window names a workspace as the person saw it when they created or
/// joined it, before any host answers; never by a name it may not show.
#[test]
fn a_window_is_told_the_name_the_record_keeps() {
    let organization = Organization::new();
    let mut joined = organization.member.kept.joined().clone();
    let named = joined.name.clone();
    assert!(!named.is_empty());
    assert_eq!(TeamWorkspace::of(&joined).name, Some(named));
    for hidden in ["", "Harbor\u{202e}", "\u{200b}"] {
        joined.name = hidden.into();
        let shown = TeamWorkspace::of(&joined);
        assert_eq!(shown.name, None, "{hidden:?}");
        assert!(serde_json::to_value(&shown).unwrap().get("name").is_none());
    }
}

#[test]
fn a_reset_asks_the_person_only_for_a_memory_that_does_not_hold() {
    use super::super::presence::Action;
    use super::super::test_host::{conversation, listed, signed};
    let organization = Organization::new();
    let general = conversation(dure_team::conversation::ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let device = Device {
        client,
        organizations: organization.member.organizations.clone(),
    };
    // A memory that holds: nothing to reset, and nobody is asked.
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    device
        .client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    let told = reset(&device, kept, |_, _| panic!("nobody is asked")).unwrap_err();
    assert_eq!(told.code, MEMORY_HOLDS);
    // Once it does not hold: the person is asked about the reset, and a
    // cancel leaves it as it is.
    let journal = organization
        .member
        .organizations
        .directory()
        .join(format!("{}.journal", kept.id()));
    std::fs::remove_file(journal).unwrap();
    let told = reset(&device, kept, |_, request| {
        assert!(matches!(request.action, Action::ResetMemory));
        // The workspace by the name the record keeps.
        assert_eq!(request.workspace, "Harbor");
        Err(PresenceError::Cancelled)
    })
    .unwrap_err();
    assert_eq!(
        (told.code, told.because),
        (NOT_CONFIRMED, Some("cancelled"))
    );
    assert!(!device.client.memory_holds(kept).unwrap());
    // Confirmed: reset, and the log read again.
    host.then(opens(3, super::super::test_host::page(&[])));
    reset(&device, kept, |_, _| Ok(())).unwrap();
    assert!(device.client.memory_holds(kept).unwrap());
}

/// A change the person or the sealed record did not allow reaches a window
/// by one name per kind: the prompt as a reset's is, an owner's authority as
/// its own, and the rest as `team_not_allowed` with its reason.
#[test]
fn a_change_not_managed_is_told_by_its_reason() {
    use dure_team::identity::{InvalidEntry, NoAuthority};
    let told = |why: NotManaged| {
        let error = TeamError::from(Failed::from(ClientError::Management(why)));
        (error.code, error.because)
    };
    let presence = NotManaged::Presence(PresenceError::Cancelled);
    assert_eq!(told(presence), (NOT_CONFIRMED, Some("cancelled")));
    let unbound = NotManaged::Presence(PresenceError::Unbound);
    assert_eq!(told(unbound), (NOT_CONFIRMED, Some("unavailable")));
    let not_owner = NotManaged::Log(InvalidEntry::NoAuthority(NoAuthority::NotAnOwner));
    assert_eq!(told(not_owner), (NOT_AN_OWNER, None));
    assert_eq!(told(NotManaged::UnknownAuthor), (NOT_SIGNED, None));
    assert_eq!(
        told(NotManaged::OtherJoin),
        (NOT_ALLOWED, Some("another_join"))
    );
    let last = NotManaged::Log(InvalidEntry::NoAuthority(NoAuthority::LastOwner));
    assert_eq!(told(last), (NOT_ALLOWED, Some("invalid_entry.last_owner")));
}

/// The hub's codes reach the window as why a hosting request was not done,
/// and one this app does not know as a hub it could not reach.
#[test]
fn a_hub_s_failure_reaches_the_window_as_why() {
    let because = |code: &str| {
        let error = hosting_failed(code);
        (error.code, error.because)
    };
    assert_eq!(
        because("team_route_unavailable"),
        (HOSTING_FAILED, Some("route"))
    );
    assert_eq!(because("team_host_full"), (HOSTING_FAILED, Some("full")));
    assert_eq!(
        because("phone_hub_home_copied"),
        (HOSTING_FAILED, Some("copied"))
    );
    assert_eq!(
        because("phone_hub_not_hosted"),
        (HOSTING_FAILED, Some("not_hosted"))
    );
    assert_eq!(
        because("phone_hub_unsupported"),
        (HOSTING_FAILED, Some("update"))
    );
    assert_eq!(
        because("team_storage_failed"),
        (HOSTING_FAILED, Some("storage"))
    );
    assert_eq!(
        because("phone_hub_operation_unknown"),
        (HOSTING_FAILED, Some("update"))
    );
    assert_eq!(because("phone_hub_failed"), (UNREACHABLE, None));
}

/// A delete is confirmed where no page can answer for it, and named as this
/// device founded it, or by its id: declined, the window is told so, and
/// the command goes no further.
#[test]
fn a_delete_is_asked_about_by_the_name_this_device_founded_it_under() {
    use super::super::presence::Action;
    let organization = Organization::new();
    let device = Device {
        client: DeviceClient::new(organization.member.organizations.clone()),
        organizations: organization.member.organizations.clone(),
    };
    // Joined, not founded: its name is not this device's to give.
    let mut asked = None;
    let told = confirm_delete_with(&device, organization.id(), |request| {
        assert!(matches!(request.action, Action::Delete));
        asked = Some(request.workspace.to_owned());
        Err(PresenceError::Cancelled)
    })
    .unwrap_err();
    assert_eq!(
        (told.code, told.because),
        (NOT_CONFIRMED, Some("cancelled"))
    );
    assert_eq!(asked.as_deref(), Some(""));
    confirm_delete_with(&device, organization.id(), |_| Ok(())).unwrap();
}

/// Deleting at this computer's hub forgets a record only when this device
/// founded it there: never one it joined, nor one founded at another hub
/// (another channel's backend, or this one before it started over).
#[test]
fn a_delete_here_forgets_only_what_this_device_founded_at_this_hub() {
    let organization = Organization::new();
    let mut joined = organization.member.kept.joined().clone();
    let this_hub = joined.host.fingerprint.clone();
    assert!(!founded_at(&joined, Some(&this_hub)));
    joined.root_key = joined.person_key;
    assert!(founded_at(&joined, Some(&this_hub)));
    assert!(!founded_at(&joined, Some("SHA256:another-hub")));
    assert!(!founded_at(&joined, None));
}

/// The native confirm puts Cancel first, which every system's dialog makes
/// its default (Return), and confirms by the confirm button alone.
#[test]
fn the_native_confirm_s_default_is_cancel() {
    let asked = presence::NativeConfirm {
        message: "Leave “Harbor”?".into(),
        confirm: "Leave “Harbor”".into(),
        cancel: "Cancel".into(),
    };
    assert_eq!(
        native_buttons(&asked),
        [("Cancel", false), ("Leave “Harbor”", true)]
    );
}

/// On macOS and Windows, rfd answers each button by its label and closing
/// by `Cancel`: only the confirm's label confirms.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn the_native_confirm_confirms_by_its_confirm_button_only() {
    use rfd::MessageDialogResult as Answer;
    let asked = presence::NativeConfirm {
        message: "Leave “Harbor”?".into(),
        confirm: "Leave “Harbor”".into(),
        cancel: "Cancel".into(),
    };
    assert!(native_confirmed(
        &Answer::Custom(asked.confirm.clone()),
        &asked
    ));
    for answer in [
        Answer::Custom("Cancel".into()),
        Answer::Cancel,
        Answer::Ok,
        Answer::Yes,
        Answer::No,
        Answer::Custom("Leave".into()),
    ] {
        assert!(!native_confirmed(&answer, &asked), "{answer:?}");
    }
}

/// A window gets a removed message as removed, with nothing of what it
/// said, its signature or its device.
#[test]
fn a_window_gets_a_removed_message_as_removed() {
    use dure_team::conversation::Message;
    let message: Message = serde_json::from_value(json!({
        "id": "msg-6", "conversation": "general", "seq": 6, "author": "prn-zoe",
        "onBehalfOf": [], "body": "", "mentions": [], "clientId": "c-6",
        "createdAtMs": 1, "deletedAtMs": 2, "replies": 0, "notDelivered": [],
        "reactions": [], "attachments": [], "device": "mdev-zoe1",
    }))
    .unwrap();
    // The verdict keeps the device for the memory; the window never sees it.
    assert!(message.device.is_some());
    let written = shown_message(super::super::messages::Shown::Removed { message });
    assert_eq!(written["shownAs"], "removed");
    assert_eq!(written["body"], "");
    assert_eq!(written["deletedAtMs"], 2);
    assert!(written.get("device").is_none() && written.get("signature").is_none());
}

/// A workspace this device can't manage any more may be forgotten here, and
/// the window is told why: one founded at another hub identity at once, one
/// joined only after its host has not answered for a week and was silent
/// within the hour too, so neither a host briefly down nor a silence from
/// before the app started invites a wipe.
#[test]
fn a_workspace_may_be_forgotten_here_only_once_it_can_t_be_managed() {
    use super::super::client::Silence;
    const DAY: u64 = 24 * 60 * 60 * 1000;
    const MINUTE: u64 = 60 * 1000;
    let organization = Organization::new();
    let joined = organization.member.kept.joined().clone();
    let this_hub = joined.host.fingerprint.clone();
    let now = 30 * DAY;
    let identities = |current: Option<&str>, retired: &[&str]| HubIdentities {
        current: current.map(str::to_owned),
        retired: retired.iter().map(|each| (*each).to_owned()).collect(),
    };
    let here = identities(Some(&this_hub), &[]);
    let hub = &here;
    let elsewhere = identities(Some("SHA256:another-hub"), &[]);
    let unknown = HubIdentities::default();
    let silent = |since: u64, latest: u64| Silence {
        since_ms: Some(since),
        latest_ms: Some(latest),
    };
    let lately = now - MINUTE;
    // Joined, its host answering or silent for less than a week: not yet,
    // wherever it is hosted.
    assert_eq!(stranded(&joined, Silence::default(), hub, now), None);
    assert_eq!(stranded(&joined, Silence::default(), &elsewhere, now), None);
    assert_eq!(
        stranded(&joined, silent(now - 6 * DAY, lately), hub, now),
        None
    );
    // Silent for a week and lately: yes, since then.
    let since_ms = now - 7 * DAY;
    assert_eq!(
        stranded(&joined, silent(since_ms, lately), hub, now),
        Some(Stranded::Silent { since_ms })
    );
    // Not silent lately, or not heard in this run: no.
    assert_eq!(
        stranded(&joined, silent(since_ms, now - 61 * MINUTE), hub, now),
        None
    );
    let unheard = Silence {
        since_ms: Some(since_ms),
        latest_ms: None,
    };
    assert_eq!(stranded(&joined, unheard, hub, now), None);
    // Founded here: never on its own at this hub, where Delete is the way
    // out, nor where this hub can't say what it is, silent or not.
    let mut founded = joined.clone();
    founded.root_key = founded.person_key;
    let week = silent(since_ms, lately);
    for at in [hub, &unknown] {
        assert_eq!(stranded(&founded, Silence::default(), at, now), None);
        assert_eq!(stranded(&founded, week, at, now), None);
    }
    // At once at an identity this home hosted and Start over set aside,
    // even when its host is also silent.
    let started_over = identities(Some("SHA256:new-hub"), &["SHA256:older", &this_hub]);
    assert_eq!(
        stranded(&founded, Silence::default(), &started_over, now),
        Some(Stranded::HostedElsewhere)
    );
    assert_eq!(
        stranded(&founded, week, &started_over, now),
        Some(Stranded::HostedElsewhere)
    );
    // Never one this home did not host: another channel's hub identity, or
    // another device's founding, silent or not.
    for at in [
        &elsewhere,
        &identities(Some("SHA256:new-hub"), &["SHA256:older"]),
    ] {
        assert_eq!(stranded(&founded, Silence::default(), at, now), None);
        assert_eq!(stranded(&founded, week, at, now), None);
    }
    // Nor one it says it runs now, whatever else it says.
    assert_eq!(
        stranded(
            &founded,
            Silence::default(),
            &identities(Some(&this_hub), &[&this_hub]),
            now
        ),
        None
    );
    // Where this hub can't say what it is, a joined one's silence counts.
    assert_eq!(
        stranded(&joined, week, &unknown, now),
        Some(Stranded::Silent { since_ms })
    );
    // A silence kept from a time still to come is no week.
    assert_eq!(stranded(&joined, silent(now + DAY, lately), hub, now), None);
    // The window reads each by its organization and why.
    let told = serde_json::to_value([
        Forgettable {
            organization: "org-a".into(),
            why: Stranded::Silent { since_ms },
        },
        Forgettable {
            organization: "org-b".into(),
            why: Stranded::HostedElsewhere,
        },
    ])
    .unwrap();
    assert_eq!(
        told,
        json!([
            { "organization": "org-a", "because": "silent", "sinceMs": since_ms },
            { "organization": "org-b", "because": "hosted_elsewhere" },
        ])
    );
}

/// What "Try all again" tells a window: each refusal by its message, in the
/// words every refusal comes in.
#[test]
fn each_change_refused_when_all_were_sent_again_is_told_by_its_message() {
    let refused = Failed::from(ClientError::Refused(
        json!({ "refused": "invalid_body", "why": "too_long" }),
    ));
    let again = TeamAgain {
        answered: 1,
        refused: vec![TeamRefusedAgain {
            message: client_id(),
            refused: refused.into(),
        }],
        unsent: 0,
    };
    assert_eq!(
        serde_json::to_value(again).unwrap(),
        json!({
            "answered": 1,
            "refused": [{
                "message": "c-1",
                "code": "team_refused",
                "refusal": { "refused": "invalid_body", "why": "too_long" },
            }],
            "unsent": 0,
        })
    );
}

/// K2's review of #1773, 2: the sender's own reading may be the one that
/// finds this device removed. It ends there, and the record is gone.
#[test]
fn a_sender_whose_reading_finds_the_device_removed_ends() {
    use super::super::log_host::LogHost;
    let mut organization = Organization::new();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    let device = Device {
        client: DeviceClient::with_calls(
            organization.member.organizations.clone(),
            Box::new(host.clone()),
        ),
        organizations: organization.member.organizations.clone(),
    };
    device.client.follow(&kept).unwrap();
    // The host went back to before Mina, then an owner removed Theo there.
    host.put_back(&organization.log[..2]);
    assert!(device.client.follow(&kept).is_ok());
    assert!(device.client.gives_back(&kept));
    let two = dure_team::identity::LogHead {
        seq: 2,
        hash: organization.log[1].hash(organization.id()).unwrap(),
    };
    let removal = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        two,
        organization.removal_of(THEO, organization.theo()),
    );
    host.put_back(&[organization.log[..2].to_vec(), vec![removal]].concat());
    give_back_turns(&device, &kept);
    assert!(organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .is_none());
}

/// The lead's recheck of #1773, 8: a sender whose host is not reached ends
/// after its tries, and leaves its place for a later reading.
#[test]
fn a_sender_whose_host_is_not_reached_ends() {
    use super::super::log_host::LogHost;
    let mut organization = Organization::new();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    let device = Device {
        client: DeviceClient::with_calls(
            organization.member.organizations.clone(),
            Box::new(host.clone()),
        ),
        organizations: organization.member.organizations.clone(),
    };
    device.client.follow(&kept).unwrap();
    host.put_back(&organization.log[..2]);
    assert!(device.client.follow(&kept).is_ok());
    assert!(device.client.gives_back(&kept));
    host.go_away();
    let giving_back =
        std::sync::Mutex::new(std::collections::HashSet::from([kept.id().to_owned()]));
    give_back_until_done(&device, &kept, &giving_back);
    assert!(super::super::lock(&giving_back).is_empty());
}

/// The lead's recheck of #1773, a note: once the record is gone, the watch
/// says `team_left` after this device's own leave, `team_removed` otherwise.
#[test]
fn a_record_gone_by_this_device_s_own_leave_is_said_as_left() {
    let home = tempfile::tempdir().unwrap();
    let state = TeamState::new(Root::At(home.path().to_path_buf()), Arc::new(|_| false));
    assert_eq!(state.gone_word("org-one"), REMOVED);
    state.left_here("org-one");
    assert_eq!(state.gone_word("org-one"), LEFT);
    assert_eq!(state.gone_word("org-two"), REMOVED);
    // In it again, as a watch that found its record shows: removed later is
    // said as removed (K2's review).
    state.in_again("org-one");
    assert_eq!(state.gone_word("org-one"), REMOVED);
}
