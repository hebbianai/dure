//! Consent for a remote backend to reach this computer's agents (#1799,
//! slice 3a), over the backend wire. The system's prompt is a fake here:
//! no test shows the real one, except one that runs only when asked to, on
//! a hosted macOS runner.
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use dure_app::{AgentQueuedTurnStore, CLIENT_LINK_CAPABILITY_V1};
use dure_backend_client::DureBackendTransportError;
use dure_backend_client::test_support::{
    local_profile, remote_profile, replace_catalog, replace_catalog_profiles,
    write_catalog_profiles, write_ssh_reference_fixture,
};
use dure_presence::{Languages, PresenceError};

use super::*;
use crate::capability_wire::clock;
use crate::client_link::{AskPresence, ConsentAsking, LinkFailure, PROMPT_WAIT};

/// `remote-b`, another server than `remote-a`'s: the same host name on
/// another port.
fn second_server() -> Value {
    let mut profile = remote_profile("remote-b", false);
    profile["transport"]["port"] = json!(2222);
    profile
}

/// The fixture's home holds the SSH profiles `remote-a` and `remote-b`
/// (pinned to `known-hosts-a` and `-b`), each of its own server, and the
/// local one.
pub(super) fn profiles(state: &ServiceState) -> std::collections::BTreeMap<String, PathBuf> {
    let paths = ssh_references(state);
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            second_server(),
        ],
    );
    paths
}

/// The host key `remote-a` and `remote-b` pin at [`HOST`], unless a test pins
/// others.
pub(super) const HOST_KEY: (&str, &str) = (
    "ssh-ed25519",
    "AAAAC3NzaC1lZDI1NTE5AAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEB",
);

/// The files the fixture's profiles name, by placeholder, with [`HOST_KEY`]
/// pinned in both known_hosts files.
fn ssh_references(state: &ServiceState) -> std::collections::BTreeMap<String, PathBuf> {
    let paths = write_ssh_reference_fixture(&state.home);
    for profile in ["remote-a", "remote-b"] {
        pin_keys(state, profile, HOST, &[HOST_KEY]);
    }
    paths
}

/// Another server's host key, of another type.
pub(super) const OTHER_KEY: (&str, &str) = (
    "ecdsa-sha2-nistp256",
    "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBAICAgICAgIC",
);

/// Pins `keys` for `profile`, `remote-a` or `remote-b`, under the known_hosts
/// name `name`, as Dure writes a profile's copy.
pub(super) fn pin_keys(state: &ServiceState, profile: &str, name: &str, keys: &[(&str, &str)]) {
    let file = profile.replace("remote-", "known-hosts-");
    let copy = dure_backend_client::pinned_keys::pinned_copy(name, keys.iter().copied());
    std::fs::write(state.home.join(file), copy).unwrap();
}

/// `remote-a` and `remote-b` as two Hosts of one server, under two names,
/// with consent for both from before anything said they reach one backend:
/// `a` is given first, each with its scope. For a home that has the fixture's
/// profiles ([`profiles`]).
pub(super) async fn two_consents_for_one_backend(state: &ServiceState, a: &str, b: &str) {
    two_consents_pinning(state, (a, b), &[HOST_KEY]).await;
}

/// [`two_consents_for_one_backend`], where `remote-b` pins `keys`.
async fn two_consents_pinning(state: &ServiceState, (a, b): (&str, &str), keys: &[(&str, &str)]) {
    pin_keys(state, "remote-b", GPU, keys);
    let catalog = |generation: &str| {
        let mut by_name = remote_profile("remote-b", false);
        by_name["transport"]["host"] = json!(GPU);
        by_name["expected"]["generation"] = json!(generation);
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            by_name,
        ]
    };
    replace_catalog_profiles(&state.home, catalog("generation-before"));
    for (profile, host, scope) in [("remote-a", HOST, a), ("remote-b", GPU, b)] {
        give_scoped(state, profile, host, scope).await;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    replace_catalog_profiles(&state.home, catalog("generation-remote-a"));
}

async fn give_scoped(state: &ServiceState, profile: &str, host: &str, scope: &str) {
    let mut body = put(profile, Some(host));
    body["scope"] = json!(scope);
    give(state, body).await.unwrap();
}

/// The system's prompt, answering `answer` after `delay` and keeping what
/// it was asked.
struct FakePresence {
    answer: Result<(), PresenceError>,
    delay: Duration,
    asked: Mutex<Vec<(String, Duration)>>,
}

impl AskPresence for FakePresence {
    fn languages(&self) -> Languages {
        Languages::default()
    }

    fn ask(&self, words: &str, limit: Duration) -> Result<(), PresenceError> {
        self.asked.lock().unwrap().push((words.to_owned(), limit));
        std::thread::sleep(self.delay);
        self.answer
    }
}

fn prompt(answer: Result<(), PresenceError>) -> Arc<FakePresence> {
    slow(answer, 0)
}

/// A prompt the person answers after `millis`.
fn slow(answer: Result<(), PresenceError>, millis: u64) -> Arc<FakePresence> {
    Arc::new(FakePresence {
        answer,
        delay: Duration::from_millis(millis),
        asked: Mutex::new(Vec::new()),
    })
}

fn shows(presence: &Arc<FakePresence>) -> ConsentAsking {
    ConsentAsking::presence(presence.clone())
}

fn asked(presence: &FakePresence) -> usize {
    presence.asked.lock().unwrap().len()
}

pub(super) async fn link_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec![CLIENT_LINK_CAPABILITY_V1.into()];
    wire.body = body;
    dispatch(state, &wire).await
}

async fn listed(state: &ServiceState) -> Value {
    link_request(state, "client_link.consents", json!({ "schemaVersion": 1 }))
        .await
        .unwrap()
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// A request a terminal sends: the host the person typed, if any.
pub(super) fn put(profile: &str, typed_host: Option<&str>) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "profileId": profile,
        "scope": "introduced",
    });
    if let Some(host) = typed_host {
        body["typedHost"] = json!(host);
    }
    body
}

pub(super) async fn give(state: &ServiceState, body: Value) -> Result<Value, BackendDispatchError> {
    link_request(state, "client_link.consent.put", body).await
}

/// Where the backend shows the prompt: `ask` shows it, and answers with its
/// code and ID; `wait` gives the person's answer.
async fn ask(
    state: &ServiceState,
    profile: &str,
    scope: &str,
) -> Result<Value, BackendDispatchError> {
    link_request(
        state,
        "client_link.consent.ask",
        json!({ "schemaVersion": 1, "profileId": profile, "scope": scope }),
    )
    .await
}

async fn wait(state: &ServiceState, asked_for: &Value) -> Result<Value, BackendDispatchError> {
    link_request(
        state,
        "client_link.consent.wait",
        json!({ "schemaVersion": 1, "askId": asked_for["askId"] }),
    )
    .await
}

/// Ends the pause, leaving `in_a_row` prompts refused in a row.
async fn pause_ends(state: &ServiceState, in_a_row: u32) {
    let seen = state.store.client_link_prompt_pause().await.unwrap();
    let ended = dure_app::ClientLinkPromptPauseV1 {
        in_a_row,
        paused_until_ms: 0,
    };
    assert!(
        state
            .store
            .replace_client_link_prompt_pause(seen, ended)
            .await
            .unwrap()
    );
}

pub(super) const HOST: &str = "build.example.test";
const WORDS_WITHOUT_CODE: &str = "allow messages from agents on the server build.example.test (port 22, user dure_runner) to reach the agents this Mac introduced to that server";

/// On Linux and Windows a terminal gives consent with the profile's host
/// typed. The consent keeps where the profile points and the host key it
/// pins, and holds until either changes; anyone may withdraw it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminal_gives_consent_that_holds_for_where_the_profile_points() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let paths = profiles(&state);
    let given = give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(given["othersDropped"], false);
    let consent = &given["consent"];
    assert_eq!(
        consent["destination"],
        json!({
            "host": HOST,
            "port": 22,
            "user": "dure_runner",
            "endpoint": "tcp 127.0.0.1:4681",
            "backendId": "backend-remote-a",
        })
    );
    assert_eq!(consent["grantedVia"], "terminal");
    assert_eq!(consent["hostKeyPin"].as_str().unwrap().len(), 64);
    let list = listed(&state).await;
    assert_eq!(list["asks"], "terminal");
    assert_eq!(list["consents"][0]["holds"], true);
    assert_eq!(list["consents"][0]["alsoFor"], json!([]));

    // The pinned host key changes: the consent no longer holds.
    std::fs::write(&paths["__KNOWN_HOSTS_A__"], b"another-host-key\n").unwrap();
    let list = listed(&state).await;
    assert_eq!(list["consents"][0]["holds"], false);
    assert_eq!(list["consents"][0]["lapsed"], "moved");
    assert!(list["consents"][0].get("alsoFor").is_none());
    pin_keys(&state, "remote-a", HOST, &[HOST_KEY]);
    assert_eq!(listed(&state).await["consents"][0]["holds"], true);

    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(listed(&state).await["consents"], json!([]));
}

/// A terminal's consent is refused for a host that isn't the profile's, or
/// none, with a code, which only a backend chooses, and for a profile that
/// isn't remote or doesn't exist.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_terminals_consent_that_cannot_be_what_it_says_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let mut with_a_code = put("remote-a", Some(HOST));
    with_a_code["code"] = json!("4821");
    for (body, code) in [
        (
            put("remote-a", Some("other.example.test")),
            "client_link_consent_host_mismatch",
        ),
        (put("remote-a", None), "client_link_consent_host_mismatch"),
        (with_a_code, "client_link_request_invalid"),
        (
            put("local", Some("localhost")),
            "client_link_profile_not_remote",
        ),
        (
            put("remote-z", Some(HOST)),
            "client_link_profile_unavailable",
        ),
    ] {
        assert_eq!(refused(give(&state, body).await), code);
    }
    assert_eq!(listed(&state).await["consents"], json!([]));
}

/// A profile that now points at another host, port, user, endpoint or
/// backend has no consent, even with the same host key pinned.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn consent_holds_only_where_the_profile_pointed() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    for (place, field, value) in [
        ("transport", "host", json!("other.example.test")),
        ("transport", "port", json!(2222)),
        ("transport", "user", json!("someone_else")),
        (
            "transport",
            "endpoint",
            json!({ "kind": "tcp", "host": "127.0.0.1", "port": 4682 }),
        ),
        ("expected", "backendId", json!("backend-elsewhere")),
    ] {
        let mut moved = remote_profile("remote-a", false);
        moved[place][field] = value;
        replace_catalog_profiles(&state.home, vec![moved]);
        assert_eq!(
            listed(&state).await["consents"][0]["holds"],
            false,
            "{field}"
        );
    }
    replace_catalog(&state.home, remote_profile("remote-a", false));
    assert_eq!(listed(&state).await["consents"][0]["holds"], true);
}

/// `profile` as a pin writes it for a backend of the Dure home at `home`
/// that serves as `generation`: at that generation's own socket.
pub(super) fn pinned(mut profile: Value, home: &str, generation: &str) -> Value {
    // The other computer's own path, whatever this one is.
    let socket = format!("{home}/{}", dure_app::generation_socket_name(generation));
    profile["transport"]["endpoint"] = json!({ "kind": "unix_socket", "path": socket });
    profile["expected"]["generation"] = json!(generation);
    profile["expected"]["capabilities"]
        .as_array_mut()
        .unwrap()
        .push(json!("backend.transport.ssh_gateway"));
    profile
}

/// An update starts a new generation of a backend, at a socket of its own
/// name, and the profile is pinned to that. Consent given before it
/// still holds, a relay's too, the same records as they were sealed. Only
/// that name may differ: at another Dure home, or with another host key, the
/// backend is another place, and what the person turned off stays off.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn consents_and_relays_outlive_an_update_of_their_backends() {
    const HOME_A: &str = "/tmp/d.1000/b.aaaaaaaaaaaaaaaa";
    const HOME_B: &str = "/tmp/d.1000/b.bbbbbbbbbbbbbbbb";
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let paths = profiles_on_two_hosts(&state);
    let a = |home: &str| {
        pinned(
            remote_profile("remote-a", false),
            home,
            &random_generation().unwrap(),
        )
    };
    let b = || {
        let mut profile = remote_profile("remote-b", false);
        profile["transport"]["host"] = json!(GPU);
        pinned(profile, HOME_B, &random_generation().unwrap())
    };
    let pin = |a: Value, b: Value| {
        let local = local_profile(&crate::fixture_stream::endpoint(
            &state.home,
            "backend.sock",
        ));
        replace_catalog_profiles(&state.home, vec![local, a, b]);
    };
    let held = [("remote-a>remote-b".to_owned(), true)];
    let lapsed = [("remote-a>remote-b".to_owned(), false)];

    let (first, b_first) = (a(HOME_A), b());
    pin(first.clone(), b_first.clone());
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    let given = listed(&state).await;

    // A is updated, then B.
    let updated = a(HOME_A);
    assert_ne!(
        updated["transport"]["endpoint"],
        first["transport"]["endpoint"]
    );
    pin(updated.clone(), b_first);
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
    assert_eq!(relays(&state).await, held);
    let b_updated = b();
    pin(updated.clone(), b_updated.clone());
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
    assert_eq!(relays(&state).await, held);
    let after = listed(&state).await;
    for (kind, record) in [("consents", "consent"), ("relays", "relay")] {
        for (before, now) in given[kind]
            .as_array()
            .unwrap()
            .iter()
            .zip(after[kind].as_array().unwrap())
        {
            assert_eq!(before[record], now[record]);
        }
    }

    // The same updates at another Dure home there, or with another key.
    pin(a("/tmp/d.1000/b.cccccccccccccccc"), b_updated.clone());
    assert!(!holds(&state, "remote-a").await);
    assert_eq!(relays(&state).await, lapsed);
    pin(updated.clone(), b_updated.clone());
    assert!(holds(&state, "remote-a").await);
    std::fs::write(&paths["__KNOWN_HOSTS_A__"], b"another-host-key\n").unwrap();
    pin(a(HOME_A), b_updated.clone());
    assert!(!holds(&state, "remote-a").await);
    assert_eq!(relays(&state).await, lapsed);
    pin_keys(&state, "remote-a", HOST, &[HOST_KEY]);
    assert!(holds(&state, "remote-a").await);

    // Turned off, then updated: still off.
    link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    pin(a(HOME_A), b_updated);
    assert!(!holds(&state, "remote-a").await);
    assert!(holds(&state, "remote-b").await);
    assert!(relays(&state).await.is_empty());
}

/// While one of two profiles of a server still pins the backend from before
/// an update, their sockets differ, and they are one backend all the same:
/// a second consent is refused while the first holds, and replaces one that
/// lapsed, so the two never hold side by side.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_second_profile_pinned_before_an_update_is_still_the_same_backend() {
    const HOME: &str = "/tmp/d.1000/b.aaaaaaaaaaaaaaaa";
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let (first, updated) = (random_generation().unwrap(), random_generation().unwrap());
    let at = |id: &str, host: &str, generation: &str| {
        let mut profile = remote_profile(id, false);
        profile["transport"]["host"] = json!(host);
        profile["trust"]["reference"] = json!("known-hosts-profile:remote-a");
        pinned(profile, HOME, generation)
    };
    let pin = |a: Value, b: Value| {
        let local = local_profile(&crate::fixture_stream::endpoint(
            &state.home,
            "backend.sock",
        ));
        replace_catalog_profiles(&state.home, vec![local, a, b]);
    };
    let mut same = at("remote-b", HOST, &updated);
    same["expected"]["backendId"] = json!("backend-remote-a");
    pin(at("remote-a", HOST, &first), same.clone());
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(
        refused(give(&state, put("remote-b", Some(HOST))).await),
        "client_link_consent_same_backend"
    );

    // A's profile points elsewhere for now, so its consent lapses and B's is
    // taken. Pointed back, A's doesn't hold beside it.
    pin(
        at("remote-a", "elsewhere.example.test", &first),
        same.clone(),
    );
    give(&state, put("remote-b", Some(HOST))).await.unwrap();
    pin(at("remote-a", HOST, &updated), same);
    assert!(holds(&state, "remote-b").await);
    assert!(!holds(&state, "remote-a").await);
}

/// After an update, one of a server's two Hosts is pinned again before the
/// other. Messages turned off on either then are off on both, also once the
/// other is pinned again, and no Run started through either comes back.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn messages_turned_off_before_the_other_host_is_pinned_again_stay_off() {
    const HOME: &str = "/tmp/d.1000/b.aaaaaaaaaaaaaaaa";
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    pin_keys(&state, "remote-b", GPU, &[HOST_KEY]);
    let (before, updated) = (random_generation().unwrap(), random_generation().unwrap());
    let pin = |a: &str, b: &str| {
        let local = local_profile(&crate::fixture_stream::endpoint(
            &state.home,
            "backend.sock",
        ));
        let mut by_name = remote_profile("remote-b", false);
        by_name["transport"]["host"] = json!(GPU);
        replace_catalog_profiles(
            &state.home,
            vec![
                local,
                pinned(remote_profile("remote-a", false), HOME, a),
                pinned(by_name, HOME, b),
            ],
        );
    };
    // Both pinned again, Dure may have stopped trusting what `remote-b` pins
    // for the moment messages are turned off.
    let pins = state.home.join("known-hosts-b");
    let pinned_before = std::fs::read(&pins).unwrap();
    for (off_on, both_have_consent, b_unreadable) in [
        ("remote-a", true, false),
        ("remote-b", true, false),
        ("remote-a", false, false),
        ("remote-a", true, true),
        ("remote-b", true, true),
    ] {
        pin(&updated, &before);
        give(&state, put("remote-a", Some(HOST))).await.unwrap();
        if both_have_consent {
            give(&state, put("remote-b", Some(GPU))).await.unwrap();
        }
        for profile in ["remote-a", "remote-b"] {
            let run = dure_app::ClientLinkRunV1 {
                profile_id: profile.into(),
                backend_id: format!("backend-{profile}"),
                operation_id: dure_app::OperationIdV1::new("operation-1").unwrap(),
                parent_agent_id: AgentIdV1::new("parent").unwrap(),
                child_agent_id: AgentIdV1::new("child").unwrap(),
                recorded_at_ms: 1,
            };
            state.store.record_client_link_run(&run).await.unwrap();
        }
        if b_unreadable {
            pin(&updated, &updated);
            std::fs::write(&pins, b"# Dure stopped trusting it\n").unwrap();
        }
        turn_off(&state, off_on).await;
        std::fs::write(&pins, &pinned_before).unwrap();
        pin(&updated, &updated);
        assert!(!holds(&state, "remote-a").await && !holds(&state, "remote-b").await);
        let children = [AgentIdV1::new("child").unwrap()];
        for profile in ["remote-a", "remote-b"] {
            let backend = format!("backend-{profile}");
            let at = (profile, backend.as_str());
            let runs = state.store.client_link_run_parents(at, &children).await;
            assert!(runs.unwrap().is_empty());
        }
    }
}

/// Two servers can answer at one address, behind two jump hosts, with one
/// account and Dure home each, so their sockets share a folder's name. Their
/// host keys tell them apart: both consents and the relay between them hold,
/// before and after either is updated.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn two_servers_at_one_address_stay_two_backends() {
    const HOME: &str = "/tmp/d.1000/b.aaaaaaaaaaaaaaaa";
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    pin_keys(&state, "remote-b", HOST, &[OTHER_KEY]);
    let pin = || {
        let local = local_profile(&crate::fixture_stream::endpoint(
            &state.home,
            "backend.sock",
        ));
        let remote = |id| {
            let mut profile = remote_profile(id, false);
            // Every backend names itself alike.
            profile["expected"]["backendId"] = json!("dure-local");
            pinned(profile, HOME, &random_generation().unwrap())
        };
        replace_catalog_profiles(
            &state.home,
            vec![local, remote("remote-a"), remote("remote-b")],
        );
    };
    pin();
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(HOST))).await.unwrap();
    give_relay(&state, "remote-a", "remote-b", Some(HOST))
        .await
        .unwrap();
    let held = [("remote-a>remote-b".to_owned(), true)];
    assert_eq!(relays(&state).await, held);
    pin();
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
    assert_eq!(relays(&state).await, held);
}

/// How this backend asks is the platform's, whoever is at the screen and
/// however it was started: a Mac always asks at the prompt, takes no typed
/// host and honours no terminal's consent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_mac_always_asks_at_the_prompt() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    state.consent_asking = ConsentAsking::of_this_platform();
    let list = listed(&state).await;
    if cfg!(target_os = "macos") {
        assert_eq!(list["asks"], "presence");
        assert_eq!(list["consents"][0]["holds"], false);
        // Refused before any prompt is shown.
        assert_eq!(
            refused(give(&state, put("remote-b", Some(HOST))).await),
            "client_link_request_invalid"
        );
    } else {
        assert_eq!(list["asks"], "terminal");
        assert_eq!(list["consents"][0]["holds"], true);
    }
}

/// On a Mac the backend asks the person itself, at the system's prompt,
/// with fixed words naming the server from its own catalog, the agents it
/// opens up and a code it chose for that one prompt. `ask` answers with the
/// code once the prompt is showing; `wait` gives the consent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_backend_asks_at_the_systems_prompt_with_its_own_code() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    let asked_for = ask(&state, "remote-a", "introduced").await.unwrap();
    let code = asked_for["code"].as_str().unwrap().to_owned();
    assert!(code.len() == 4 && code.bytes().all(|byte| byte.is_ascii_digit()));
    assert_eq!(
        *presence.asked.lock().unwrap(),
        vec![(format!("{WORDS_WITHOUT_CODE} (code {code})"), PROMPT_WAIT)]
    );
    let consent = wait(&state, &asked_for).await.unwrap();
    assert_eq!(consent["consent"]["grantedVia"], "presence");
    let list = listed(&state).await;
    assert_eq!(list["asks"], "presence");
    assert_eq!(list["consents"][0]["holds"], true);

    // Even a passed prompt pauses the next.
    assert_eq!(
        refused(ask(&state, "remote-b", "any").await),
        "client_link_consent_paused"
    );
    pause_ends(&state, 0).await;
    let wider = ask(&state, "remote-b", "any").await.unwrap();
    wait(&state, &wider).await.unwrap();
    assert_eq!(
        presence.asked.lock().unwrap()[1].0,
        format!(
            "allow messages from agents on the server build.example.test (port 2222, user \
             dure_runner) to reach any agent on this Mac (code {})",
            wider["code"].as_str().unwrap()
        )
    );

    // Consent given at the prompt holds for a backend that asks at a
    // terminal too.
    state.consent_asking = ConsentAsking::Terminal;
    assert_eq!(listed(&state).await["consents"][0]["holds"], true);
}

/// A prompt the person didn't pass gives no consent, and nothing falls back
/// to another way of asking. A prompt that ends at once is told by `ask`
/// itself, before any code is given; a later one by `wait`.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_prompt_that_is_not_passed_gives_no_consent() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for (answer, code) in [
        (PresenceError::Cancelled, "client_link_consent_declined"),
        (PresenceError::Failed, "client_link_consent_declined"),
        (PresenceError::Busy, "client_link_consent_busy"),
        (
            PresenceError::Unavailable,
            "client_link_consent_unavailable",
        ),
    ] {
        pause_ends(&state, 0).await;
        state.consent_asking = shows(&prompt(Err(answer)));
        assert_eq!(refused(ask(&state, "remote-a", "introduced").await), code);
    }
    pause_ends(&state, 0).await;
    state.consent_asking = shows(&slow(Err(PresenceError::Cancelled), 600));
    let asked_for = ask(&state, "remote-a", "introduced").await.unwrap();
    assert_eq!(
        refused(wait(&state, &asked_for).await),
        "client_link_consent_declined"
    );
    assert_eq!(listed(&state).await["consents"], json!([]));
}

/// The store counts a prompt as refused before it is shown. A backend
/// stopped while its prompt is open, and started again, shows no other until
/// that prompt couldn't still be open and its pause is over.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_prompt_is_counted_before_it_is_shown() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let open = slow(Ok(()), 1_500);
    state.consent_asking = shows(&open);
    let before = clock().unwrap();
    ask(&state, "remote-a", "introduced").await.unwrap();
    let claimed = state
        .store
        .client_link_prompt_pause()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.in_a_row, 1);
    assert!(claimed.paused_until_ms >= before + 125_000 + 30_000);
    // Started again while the prompt is open: a new backend, a new lock.
    let again = prompt(Ok(()));
    state.consent_asking = shows(&again);
    assert_eq!(
        refused(ask(&state, "remote-b", "introduced").await),
        "client_link_consent_paused"
    );
    assert_eq!(asked(&again), 0);
}

/// After a refusal the pause doubles with each in a row, and a pass ends the
/// run but still pauses. A prompt that couldn't be shown leaves the run as
/// it was, with no pause.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_pause_grows_with_refusals_and_a_pass_ends_the_run() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    pause_ends(&state, 1).await;
    state.consent_asking = shows(&prompt(Err(PresenceError::Failed)));
    let before = clock().unwrap();
    ask(&state, "remote-a", "introduced").await.unwrap_err();
    let pause = state
        .store
        .client_link_prompt_pause()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pause.in_a_row, 2);
    assert!(pause.paused_until_ms >= before + 60_000);
    assert!(pause.paused_until_ms <= clock().unwrap() + 60_000);

    pause_ends(&state, 3).await;
    let unshown = prompt(Err(PresenceError::Unavailable));
    state.consent_asking = shows(&unshown);
    for _ in 0..2 {
        ask(&state, "remote-a", "introduced").await.unwrap_err();
    }
    assert_eq!(asked(&unshown), 2);
    assert_eq!(
        state
            .store
            .client_link_prompt_pause()
            .await
            .unwrap()
            .unwrap()
            .in_a_row,
        3
    );

    state.consent_asking = shows(&prompt(Ok(())));
    let asked_for = ask(&state, "remote-a", "introduced").await.unwrap();
    wait(&state, &asked_for).await.unwrap();
    let pause = state
        .store
        .client_link_prompt_pause()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pause.in_a_row, 0);
    assert!(pause.holds_at(clock().unwrap()));
}

/// Once `ask` handed out the code the prompt was on the screen, so any
/// ending other than a pass counts as a refusal: a late "couldn't show it",
/// as when the system's own prompt process is stopped, keeps the claim and
/// its pause.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_prompt_that_ends_unshown_after_its_code_was_given_counts_as_refused() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for late in [PresenceError::Unavailable, PresenceError::Busy] {
        pause_ends(&state, 0).await;
        state.consent_asking = shows(&slow(Err(late), 600));
        let asked_for = ask(&state, "remote-a", "introduced").await.unwrap();
        wait(&state, &asked_for).await.unwrap_err();
        let pause = state
            .store
            .client_link_prompt_pause()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pause.in_a_row, 1, "{late:?}");
        assert!(pause.holds_at(clock().unwrap()), "{late:?}");
    }
}

/// A pause stamped further ahead than any prompt could have set, as after
/// the clock moved back, costs at most one pause.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_pause_from_the_future_costs_at_most_one_pause() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let seen = state.store.client_link_prompt_pause().await.unwrap();
    let ahead = dure_app::ClientLinkPromptPauseV1 {
        in_a_row: 2,
        paused_until_ms: i64::MAX / 2,
    };
    assert!(
        state
            .store
            .replace_client_link_prompt_pause(seen, ahead)
            .await
            .unwrap()
    );
    state.consent_asking = shows(&prompt(Ok(())));
    assert_eq!(
        refused(ask(&state, "remote-a", "introduced").await),
        "client_link_consent_paused"
    );
    let pause = state
        .store
        .client_link_prompt_pause()
        .await
        .unwrap()
        .unwrap();
    assert!(
        pause.paused_until_ms
            <= clock().unwrap() + 125_000 + dure_app::CLIENT_LINK_LONGEST_PAUSE_MS
    );
}

/// One prompt is open at a time: a second ask while it is open is told so
/// and shows nothing. Only the latest ask can be waited for.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_second_ask_while_the_prompt_is_open_is_busy() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let open = slow(Ok(()), 600);
    state.consent_asking = shows(&open);
    let first = ask(&state, "remote-a", "introduced").await.unwrap();
    assert_eq!(
        refused(ask(&state, "remote-b", "any").await),
        "client_link_consent_busy"
    );
    assert_eq!(asked(&open), 1);
    assert_eq!(
        refused(wait(&state, &json!({ "askId": "0".repeat(32) })).await),
        "client_link_ask_unknown"
    );
    wait(&state, &first).await.unwrap();
}

/// A backend that shows the prompt takes no consent at a terminal, and
/// honours only consent given at its prompt: a terminal's can have come
/// from an agent that sent the host itself. A terminal backend shows no
/// prompt.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_backend_that_shows_the_prompt_honours_only_consent_given_there() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(
        refused(ask(&state, "remote-a", "introduced").await),
        "client_link_request_invalid"
    );
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    let list = listed(&state).await;
    assert_eq!(list["consents"][0]["holds"], false);
    assert_eq!(list["consents"][0]["lapsed"], "terminal");
    for body in [put("remote-b", Some(HOST)), put("remote-b", None)] {
        assert_eq!(
            refused(give(&state, body).await),
            "client_link_request_invalid"
        );
    }
    assert_eq!(asked(&presence), 0);
    let asked_for = ask(&state, "remote-a", "introduced").await.unwrap();
    wait(&state, &asked_for).await.unwrap();
    let list = listed(&state).await;
    assert_eq!(list["consents"][0]["consent"]["grantedVia"], "presence");
    assert_eq!(list["consents"][0]["holds"], true);
    assert!(list["consents"][0].get("lapsed").is_none());
}

/// Consents of profiles the catalog no longer has are forgotten whenever
/// consents are read, so a profile added again under the same ID starts
/// without one.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn consent_for_a_removed_profile_is_forgotten() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for profile in ["remote-a", "remote-b"] {
        give(&state, put(profile, Some(HOST))).await.unwrap();
    }
    replace_catalog(&state.home, remote_profile("remote-a", false));
    let list = listed(&state).await;
    assert_eq!(list["consents"].as_array().unwrap().len(), 1);
    assert_eq!(list["consents"][0]["consent"]["profileId"], "remote-a");
    // Forgetting is a change: the consent left is checked under the key it
    // was sealed under again.
    assert_eq!(list["consents"][0]["holds"], true);
    replace_catalog_profiles(
        &state.home,
        vec![remote_profile("remote-a", false), second_server()],
    );
    assert_eq!(
        listed(&state).await["consents"].as_array().unwrap().len(),
        1
    );
}

/// The rows the store keeps, which an agent with the store's file can read
/// and write back.
async fn rows(state: &ServiceState) -> Vec<dure_app::ClientLinkConsentV1> {
    state.store.client_link_consents().await.unwrap()
}

/// Whether the listing says `profile`'s consent holds.
async fn holds(state: &ServiceState, profile: &str) -> bool {
    let list = listed(state).await;
    list["consents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["consent"]["profileId"] == profile)
        .is_some_and(|row| row["holds"] == true)
}

/// A consent written into the backend's store by hand, or one whose fields
/// were changed there, never holds: only this backend's key seals one.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_consent_written_into_the_store_never_holds() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let given = rows(&state).await.remove(0);
    assert_eq!(given.mac.len(), 64);
    assert!(holds(&state, "remote-a").await);
    for forged in [
        dure_app::ClientLinkConsentV1 {
            mac: String::new(),
            ..given.clone()
        },
        dure_app::ClientLinkConsentV1 {
            mac: "0".repeat(64),
            ..given.clone()
        },
        dure_app::ClientLinkConsentV1 {
            scope: dure_app::ClientLinkScopeV1::Any,
            ..given.clone()
        },
        dure_app::ClientLinkConsentV1 {
            profile_id: "remote-b".into(),
            ..given.clone()
        },
    ] {
        let mut written = vec![forged.clone()];
        if forged.profile_id != given.profile_id {
            written.push(given.clone());
        }
        state
            .store
            .replace_client_link_consents(&written, &[], &[])
            .await
            .unwrap();
        assert!(!holds(&state, &forged.profile_id).await, "{forged:?}");
        let list = listed(&state).await;
        let row = list["consents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["consent"]["profileId"] == forged.profile_id.as_str())
            .unwrap()
            .clone();
        assert_eq!(row["lapsed"], "unconfirmed", "{forged:?}");
    }
}

/// Every change seals the consents left under a new key: a row saved from
/// before the person narrowed or withdrew a consent, and written back,
/// doesn't hold. Consents a change leaves alone still do.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_consent_saved_from_before_a_change_never_holds_again() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let mut wide = put("remote-a", Some(HOST));
    wide["scope"] = json!("any");
    give(&state, wide).await.unwrap();
    give(&state, put("remote-b", Some(HOST))).await.unwrap();
    let before = rows(&state).await;
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);

    // Narrowed, then the wide row written back.
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert!(holds(&state, "remote-b").await);
    state
        .store
        .replace_client_link_consents(&before, &[], &[])
        .await
        .unwrap();
    assert!(!holds(&state, "remote-a").await);
    assert!(!holds(&state, "remote-b").await);

    // Withdrawn, then written back.
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let kept = rows(&state).await;
    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    state
        .store
        .replace_client_link_consents(&kept, &[], &[])
        .await
        .unwrap();
    assert!(!holds(&state, "remote-a").await);
}

/// Without a key the backend honours no consent; the next consent makes
/// one, and only it holds. With a key it can't read, it honours none, gives
/// none and shows no prompt for one, and withdrawing still works.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_new_consent_key_drops_every_consent() {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let key = root.path().join("client-link-consent.key");
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    std::fs::write(&key, b"not a key").unwrap();
    assert!(!holds(&state, "remote-a").await);
    give(&state, put("remote-b", Some(HOST))).await.unwrap();
    let list = listed(&state).await;
    assert_eq!(list["consents"].as_array().unwrap().len(), 1);
    assert_eq!(list["consents"][0]["consent"]["profileId"], "remote-b");
    assert_eq!(list["consents"][0]["holds"], true);

    std::fs::remove_file(&key).unwrap();
    std::fs::create_dir(&key).unwrap();
    assert!(!holds(&state, "remote-b").await);
    assert_eq!(
        refused(give(&state, put("remote-a", Some(HOST))).await),
        "client_link_key_unavailable"
    );
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    assert_eq!(
        refused(ask(&state, "remote-a", "introduced").await),
        "client_link_key_unavailable"
    );
    assert_eq!(asked(&presence), 0);
    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-b" }),
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(listed(&state).await["consents"], json!([]));
}

/// Withdrawing while the key can't be read retires it: nothing holds until
/// the next change replaces it, so a saved copy of the withdrawn consent,
/// written back once the key can be read again, never holds, and the next
/// consent starts from none.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_consent_withdrawn_without_its_key_never_comes_back() {
    let (root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for profile in ["remote-a", "remote-b"] {
        give(&state, put(profile, Some(HOST))).await.unwrap();
    }
    let saved = rows(&state).await;
    let key = root.path().join("client-link-consent.key");
    let kept = std::fs::read(&key).unwrap();
    std::fs::remove_file(&key).unwrap();
    std::fs::create_dir(&key).unwrap();
    let withdrawn = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    assert_eq!(withdrawn["removed"], true);
    assert_eq!(withdrawn["othersStopped"], true);

    // The key can be read again, and the saved rows are written back.
    std::fs::remove_dir(&key).unwrap();
    std::fs::write(&key, &kept).unwrap();
    state
        .store
        .replace_client_link_consents(&saved, &[], &[])
        .await
        .unwrap();
    assert_eq!(listed(&state).await["keyUsable"], false);
    assert!(!holds(&state, "remote-a").await);
    assert!(!holds(&state, "remote-b").await);

    // The next consent replaces the key, starts from none and says so.
    let given = give(&state, put("remote-b", Some(HOST))).await.unwrap();
    assert_eq!(given["othersDropped"], true);
    let list = listed(&state).await;
    assert_eq!(list["keyUsable"], true);
    assert_eq!(list["consents"].as_array().unwrap().len(), 1);
    assert_eq!(list["consents"][0]["consent"]["profileId"], "remote-b");
    assert!(holds(&state, "remote-b").await);
    assert!(!holds(&state, "remote-a").await);
    state
        .store
        .replace_client_link_consents(&saved, &[], &[])
        .await
        .unwrap();
    assert!(!holds(&state, "remote-a").await);
    assert!(!holds(&state, "remote-b").await);
}

/// A store that takes the new key but not the consents under it: the
/// consent isn't given, the words say none holds, a withdrawal still holds
/// and says the others stopped, and the rows from before never hold again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn consents_lost_after_the_key_changed_are_said_lost() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let saved = rows(&state).await;
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(&state.descriptor.database_path),
    )
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER no_consents BEFORE INSERT ON client_link_consents \
         BEGIN SELECT RAISE(ABORT, 'no consents'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        refused(give(&state, put("remote-b", Some(HOST))).await),
        "client_link_consents_dropped"
    );
    assert!(!holds(&state, "remote-a").await);
    let withdrawn = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    assert_eq!(withdrawn["removed"], true);
    assert_eq!(withdrawn["othersStopped"], true);
    sqlx::query("DROP TRIGGER no_consents")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    state
        .store
        .replace_client_link_consents(&saved, &[], &[])
        .await
        .unwrap();
    assert!(!holds(&state, "remote-a").await);
}

/// The real prompt, for a hosted macOS runner with its account logged in at
/// the screen, where the probe workflow takes a screenshot of it: never
/// where a person works. It runs only with `DURE_SHOW_THE_REAL_PROMPT=1`
/// and `--ignored`. Nobody answers, so after the wait the prompt closes as
/// declined, and the next ask is paused without a prompt.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(target_os = "macos")]
#[ignore = "shows the system's prompt"]
#[tokio::test]
async fn the_real_prompt_closes_unanswered_and_pauses_the_next() {
    if std::env::var_os("DURE_SHOW_THE_REAL_PROMPT").is_none() {
        return;
    }
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    state.consent_asking = ConsentAsking::of_this_platform();
    let started = std::time::Instant::now();
    let asked_for = ask(&state, "remote-a", "any").await.unwrap();
    println!("the prompt's code: {}", asked_for["code"]);
    assert_eq!(
        refused(wait(&state, &asked_for).await),
        "client_link_consent_declined"
    );
    assert!(started.elapsed() >= PROMPT_WAIT);
    assert_eq!(
        refused(ask(&state, "remote-a", "any").await),
        "client_link_consent_paused"
    );
}

/// Link timing for tests: waits in milliseconds, but no sweep comes by itself
/// while a test runs, however slow the machine: a test brings one with
/// [`sweep`].
const FAST: crate::client_link::LinkTiming = crate::client_link::LinkTiming {
    read_wait: Duration::from_millis(200),
    first_retry: Duration::from_millis(20),
    longest_retry: Duration::from_millis(160),
    sweep: Duration::from_secs(60 * 60),
    least_between_reads: Duration::from_millis(20),
    held_long_enough: Duration::from_secs(60),
    relay_held_at_most: Duration::from_secs(60 * 60),
};

/// What a fake remote does.
#[derive(Clone, Copy)]
enum Remote {
    /// One message waits there, unsettled, at sequence 1; after it the
    /// remote waits the read's whole wait for more.
    OneUnsettled,
    /// Like `OneUnsettled`, but every connection breaks after one answer.
    BreaksAfterAnswering,
    /// Every read answers at once with nothing.
    EmptyAtOnce,
    /// A read never answers.
    Silent,
    /// It can't be reached.
    Unreachable,
    /// The SSH server refused the login.
    LoginDenied,
    /// Its profile doesn't name the outbox's capability.
    Unsupported,
    /// It answers with more entries than a page holds.
    TooMany,
    /// Every read answers with a full page of new entries, for ever.
    Inventing,
    /// 23 messages for the agent named `chat-coordinator` wait at
    /// sequences 1 to 23, read in pages of 16 and 7; after them the remote
    /// waits.
    Flooding,
    /// 40 messages for the terminal agent `coordinator-1` wait at sequences 1
    /// to 40, then one for `chat-coordinator` at 41, read in pages of 16;
    /// after them the remote waits.
    Crowding,
    /// As `Flooding`, each message from an agent of its own there,
    /// `agent-remote-1` to `agent-remote-23`.
    FloodingFromMany,
    /// Three entries wait at sequences 1 to 3: a message for the agent
    /// named `chat-coordinator` (its Agent ID), one for an agent that isn't
    /// here, and one this computer can't read; after them the remote waits.
    Carrying,
    /// Three child results wait at sequences 1 to 3, from `agent-child-1`
    /// for the Agent ID `chat-coordinator`: a finished turn and then the
    /// exit of Run `operation-child-1`, and a finished turn of a Run this
    /// computer never started; after them the remote waits.
    Reporting,
    /// 20 child results wait at sequences 1 to 20, one from each of
    /// `agent-child-1` to `agent-child-20` for Run `operation-child-N`, for
    /// the Agent ID `chat-coordinator`; after them the remote waits.
    Finishing,
    /// On `remote-a`, 20 relays wait at sequences 1 to 20, from
    /// `agent-remote-1` for the Agent ID `agent-b-1` on the profile
    /// `remote-b`; after them, and on any other profile, the remote waits.
    Relaying,
}

/// The entry ID of the `n`th entry the carrying remote hands out.
fn carried(n: u64) -> String {
    format!("{n:032x}")
}

#[derive(Default)]
struct RemoteLog {
    opens: Vec<String>,
    /// The host each open dialed.
    dialed: Vec<String>,
    /// Each read's profile and cursor.
    reads: Vec<(String, u64)>,
    /// Reads dropped before they answered.
    cut_short: usize,
    /// What the link reported, by entry.
    settled: Vec<(String, dure_app::ClientOutboxOutcomeV1)>,
    /// When A handed out each relay and when it received its settlement.
    relay_read_ms: BTreeMap<String, i64>,
    relay_settled_ms: BTreeMap<String, i64>,
    /// The next report fails, as a connection that drops does.
    fail_next_settle: bool,
    /// Its profile reaches nothing from then on.
    unreachable_after_a_failed_settle: bool,
    /// The kinds each read accepted.
    accepts: Vec<Vec<String>>,
    /// The profiles that reach nothing now.
    unreachable: Vec<String>,
    deny_b: bool,
    disconnect_b: bool,
}

struct FakeRemotes {
    remote: Remote,
    log: Arc<Mutex<RemoteLog>>,
}

struct FakeRemote {
    remote: Remote,
    profile_id: String,
    answered: bool,
    log: Arc<Mutex<RemoteLog>>,
}

/// Counts a read dropped before it answered.
struct CutShort(Arc<Mutex<RemoteLog>>, bool);

impl Drop for CutShort {
    fn drop(&mut self) {
        if !self.1 {
            self.0.lock().unwrap().cut_short += 1;
        }
    }
}

impl crate::client_link::RemoteOutboxes for FakeRemotes {
    fn open<'a>(
        &'a self,
        _home: &'a Path,
        consent: &'a dure_app::ClientLinkConsentV1,
    ) -> crate::client_link::Boxed<
        'a,
        Result<Box<dyn crate::client_link::RemoteOutbox>, crate::client_link::LinkFailure>,
    > {
        Box::pin(async move {
            {
                let mut log = self.log.lock().unwrap();
                log.opens.push(consent.profile_id.clone());
                log.dialed.push(consent.destination.host.clone());
                if log.deny_b && consent.profile_id == "remote-b" {
                    return Err(LinkFailure::LoginDenied);
                }
                if log.unreachable.contains(&consent.profile_id) {
                    return Err(crate::client_link::LinkFailure::Unreachable);
                }
            }
            match self.remote {
                Remote::Unreachable => {
                    let stopped = DureBackendTransportError::with_details(
                        "backend_transport_ssh_route_failed",
                        "the connection to the jump host bastion-2 was refused",
                        Some(json!({ "jumpHost": { "name": "bastion-2", "failure": "refused" } })),
                    );
                    Err(stopped.into())
                }
                Remote::LoginDenied => Err(DureBackendTransportError::with_details(
                    "backend_transport_ssh_failed",
                    "fixture",
                    Some(json!({"login":"denied"})),
                )
                .into()),
                Remote::Unsupported => Err(crate::client_link::LinkFailure::Unsupported),
                remote => Ok(Box::new(FakeRemote {
                    remote,
                    profile_id: consent.profile_id.clone(),
                    answered: false,
                    log: Arc::clone(&self.log),
                })
                    as Box<dyn crate::client_link::RemoteOutbox>),
            }
        })
    }
}

impl crate::client_link::RemoteOutbox for FakeRemote {
    fn read<'a>(
        &'a mut self,
        request: &'a dure_app::ClientOutboxReadRequestV1,
    ) -> crate::client_link::Boxed<
        'a,
        Result<dure_app::ClientOutboxPageV1, crate::client_link::LinkFailure>,
    > {
        Box::pin(async move {
            self.log
                .lock()
                .unwrap()
                .reads
                .push((self.profile_id.clone(), request.after_sequence));
            self.log
                .lock()
                .unwrap()
                .accepts
                .push(request.accepts.clone());
            let mut cut_short = CutShort(Arc::clone(&self.log), false);
            let page = |entries: usize, next_sequence| dure_app::ClientOutboxPageV1 {
                schema_version: 1,
                epoch: "e".repeat(32),
                entries: vec![json!({ "entryId": "x" }); entries],
                next_sequence,
                more: false,
            };
            if self.profile_id == "remote-b" && self.log.lock().unwrap().disconnect_b {
                return Err(LinkFailure::Unreachable);
            }
            if matches!(self.remote, Remote::BreaksAfterAnswering) && self.answered {
                cut_short.1 = true;
                return Err(crate::client_link::LinkFailure::Unreachable);
            }
            let many = matches!(self.remote, Remote::FloodingFromMany);
            let message = |n: u64| {
                let sender = if many { n } else { 1 };
                let crowded = matches!(self.remote, Remote::Crowding) && n <= 40;
                let recipient = if crowded {
                    "coordinator-1"
                } else {
                    "chat-coordinator"
                };
                json!({
                    "schemaVersion": 1,
                    "entryId": carried(n),
                    "sequence": n,
                    "clientId": request.client.client_id,
                    "recipient": { "name": recipient },
                    "sender": { "agentId": format!("agent-remote-{sender}") },
                    "content": { "kind": "message", "text": "hi" },
                    "createdAtMs": 1,
                    "expiresAtMs": i64::MAX,
                })
            };
            let waiting = if matches!(self.remote, Remote::Crowding) {
                41
            } else {
                23
            };
            let answer = match self.remote {
                // Only A, remote-a, holds relays; B's own outbox is empty.
                Remote::Relaying
                    if self.profile_id == "remote-a" && request.after_sequence < 20 =>
                {
                    let relay = |n: u64| {
                        json!({
                            "schemaVersion": 1,
                            "entryId": carried(n),
                            "sequence": n,
                            "clientId": request.client.client_id,
                            "recipient": { "relay": { "profileId": "remote-b", "agentId": "agent-b-1" } },
                            "sender": { "agentId": "agent-remote-1" },
                            "content": { "kind": "message", "text": format!("relay {n}") },
                            "createdAtMs": 1,
                            "expiresAtMs": i64::MAX,
                        })
                    };
                    // A page holds at most 16.
                    let first = request.after_sequence + 1;
                    let last = (first + 15).min(20);
                    let entries = (first..=last).map(relay).collect();
                    let read_ms = clock().unwrap();
                    self.log
                        .lock()
                        .unwrap()
                        .relay_read_ms
                        .extend((first..=last).map(|n| (carried(n), read_ms)));
                    dure_app::ClientOutboxPageV1 {
                        schema_version: 1,
                        epoch: "e".repeat(32),
                        entries,
                        next_sequence: last,
                        more: last < 20,
                    }
                }
                Remote::Flooding | Remote::FloodingFromMany | Remote::Crowding
                    if request.after_sequence < waiting =>
                {
                    let first = request.after_sequence + 1;
                    let last = (first + 15).min(waiting);
                    dure_app::ClientOutboxPageV1 {
                        schema_version: 1,
                        epoch: "e".repeat(32),
                        entries: (first..=last).map(message).collect(),
                        next_sequence: last,
                        more: last < waiting,
                    }
                }
                Remote::Carrying if request.after_sequence < 3 => {
                    let entry = |n: u64, recipient: &str| {
                        json!({
                            "schemaVersion": 1,
                            "entryId": carried(n),
                            "sequence": n,
                            "clientId": request.client.client_id,
                            "recipient": { "name": recipient },
                            "sender": { "agentId": "agent-remote-1", "name": "builder" },
                            "content": { "kind": "message", "text": "the build is green" },
                            "createdAtMs": 1,
                            "expiresAtMs": i64::MAX,
                        })
                    };
                    dure_app::ClientOutboxPageV1 {
                        schema_version: 1,
                        epoch: "e".repeat(32),
                        entries: vec![
                            entry(1, "chat-coordinator"),
                            entry(2, "nobody-here"),
                            json!({ "entryId": carried(3), "content": "?" }),
                        ],
                        next_sequence: 3,
                        more: false,
                    }
                }
                Remote::Reporting if request.after_sequence < 3 => {
                    let result = |n: u64, operation: &str, outcome: &str| {
                        json!({
                            "schemaVersion": 1,
                            "entryId": carried(n),
                            "sequence": n,
                            "clientId": request.client.client_id,
                            "recipient": { "agentId": "chat-coordinator" },
                            "sender": { "agentId": "agent-child-1", "name": "fix-12" },
                            "content": {
                                "kind": "child_result", "operationId": operation, "outcome": outcome
                            },
                            "createdAtMs": 1,
                            "expiresAtMs": i64::MAX,
                        })
                    };
                    dure_app::ClientOutboxPageV1 {
                        schema_version: 1,
                        epoch: "e".repeat(32),
                        entries: vec![
                            result(1, "operation-child-1", "turn_completed"),
                            result(2, "operation-child-1", "exited"),
                            result(3, "operation-never-started", "turn_completed"),
                        ],
                        next_sequence: 3,
                        more: false,
                    }
                }
                Remote::Finishing if request.after_sequence < 20 => {
                    let result = |n: u64| {
                        json!({
                            "schemaVersion": 1,
                            "entryId": carried(n),
                            "sequence": n,
                            "clientId": request.client.client_id,
                            "recipient": { "agentId": "chat-coordinator" },
                            "sender": { "agentId": format!("agent-child-{n}") },
                            "content": {
                                "kind": "child_result",
                                "operationId": format!("operation-child-{n}"),
                                "outcome": "exited"
                            },
                            "createdAtMs": 1,
                            "expiresAtMs": i64::MAX,
                        })
                    };
                    let first = request.after_sequence + 1;
                    let last = (first + 15).min(20);
                    dure_app::ClientOutboxPageV1 {
                        schema_version: 1,
                        epoch: "e".repeat(32),
                        entries: (first..=last).map(result).collect(),
                        next_sequence: last,
                        more: last < 20,
                    }
                }
                Remote::Carrying
                | Remote::Flooding
                | Remote::FloodingFromMany
                | Remote::Crowding
                | Remote::Reporting
                | Remote::Finishing
                | Remote::Relaying => {
                    tokio::time::sleep(Duration::from_millis(request.wait_ms)).await;
                    page(0, request.after_sequence)
                }
                Remote::OneUnsettled | Remote::BreaksAfterAnswering
                    if request.after_sequence < 1 =>
                {
                    page(1, 1)
                }
                Remote::OneUnsettled | Remote::BreaksAfterAnswering => {
                    tokio::time::sleep(Duration::from_millis(request.wait_ms)).await;
                    page(0, request.after_sequence)
                }
                Remote::EmptyAtOnce => page(0, request.after_sequence),
                Remote::Silent => std::future::pending().await,
                Remote::TooMany => page(dure_app::CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1 + 1, 17),
                Remote::Inventing => page(
                    dure_app::CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1,
                    request.after_sequence + 16,
                ),
                Remote::Unreachable | Remote::Unsupported | Remote::LoginDenied => {
                    unreachable!("never opened")
                }
            };
            self.answered = true;
            cut_short.1 = true;
            Ok(answer)
        })
    }

    fn settle<'a>(
        &'a mut self,
        request: &'a dure_app::ClientOutboxSettleRequestV1,
    ) -> crate::client_link::Boxed<'a, Result<(), crate::client_link::LinkFailure>> {
        Box::pin(async move {
            let mut log = self.log.lock().unwrap();
            if std::mem::take(&mut log.fail_next_settle) {
                if log.unreachable_after_a_failed_settle {
                    log.unreachable.push(self.profile_id.clone());
                }
                return Err(crate::client_link::LinkFailure::Unreachable);
            }
            if matches!(self.remote, Remote::Relaying) {
                let settled_ms = clock().unwrap();
                log.relay_settled_ms.extend(
                    request
                        .settlements
                        .iter()
                        .map(|settlement| (settlement.entry_id.clone(), settled_ms)),
                );
            }
            log.settled.extend(
                request
                    .settlements
                    .iter()
                    .map(|settlement| (settlement.entry_id.clone(), settlement.outcome)),
            );
            drop(log);
            Ok(())
        })
    }
}

/// A fixture with remote-a consented to at a terminal, links timed for
/// tests, and the fake remote.
async fn linked(remote: Remote) -> (TempDir, Arc<ServiceState>, Arc<Mutex<RemoteLog>>) {
    linked_as(remote, true).await
}

async fn linked_as(
    remote: Remote,
    authority: bool,
) -> (TempDir, Arc<ServiceState>, Arc<Mutex<RemoteLog>>) {
    linked_with(remote, authority, FAST).await
}

async fn linked_with(
    remote: Remote,
    authority: bool,
    timing: crate::client_link::LinkTiming,
) -> (TempDir, Arc<ServiceState>, Arc<Mutex<RemoteLog>>) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    if authority {
        make_fixture_mutation_authority(&mut state);
    }
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let log = Arc::new(Mutex::new(RemoteLog::default()));
    state.client_links = Arc::new(crate::client_link::Links::new(
        timing,
        crate::client_link::Rates::STANDARD,
    ));
    state.remote_outboxes = Arc::new(FakeRemotes {
        remote,
        log: Arc::clone(&log),
    });
    let state = Arc::new(state);
    assert_eq!(state.is_mutation_authority(), authority);
    (root, state, log)
}

/// Moves the clock to the keeper's next sweep under [`FAST`].
async fn sweep() {
    clock_advances(FAST.sweep).await;
}

/// Waits until `remote-a`'s link has parked with more than `opens` opens made,
/// and returns how many there were by then and its failures in a row. The link
/// doesn't read as parked between two tries, so the count is all of them.
async fn parked_after(state: &ServiceState, log: &Mutex<RemoteLog>, opens: usize) -> (usize, u32) {
    let now = || {
        let made = log.lock().unwrap().opens.len();
        let link = state.client_links.state("remote-a")?;
        (made > opens && link.phase == crate::client_link::LinkPhase::Parked)
            .then_some((made, link.failures_in_a_row))
    };
    eventually(async || now().is_some())
        .await
        .unwrap_or_else(|_| {
            panic!(
                "the link did not park after more than {opens} opens: {} opens, {:?}",
                log.lock().unwrap().opens.len(),
                state.client_links.state("remote-a")
            )
        });
    // Let the keeper take in that the link ended, so that what the test does
    // next comes after whatever the keeper does about it.
    tokio::task::yield_now().await;
    now().expect("the link tried again after it had parked")
}

/// Checks that `remote-a`'s parked link tries nothing before the keeper's next
/// sweep under [`FAST`] is due, which is a minute after the clock stops here.
/// The short real wait only lets a try that shouldn't be there show: a slow
/// machine can miss one, and never fails without one.
async fn stays_parked(state: &ServiceState, log: &Mutex<RemoteLog>) {
    let opens = log.lock().unwrap().opens.len();
    clock_advances(FAST.sweep - Duration::from_secs(60)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        log.lock().unwrap().opens.len(),
        opens,
        "a parked link tried before the sweep was due"
    );
    assert_eq!(
        state.client_links.state("remote-a").unwrap().phase,
        crate::client_link::LinkPhase::Parked
    );
}

/// A message that waits unsettled is fetched once: the link reads on from
/// where the last read ended, so each later read waits on the remote for
/// the read's whole wait instead of coming back at once. Only consents that
/// hold have a link, and the listing shows it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_link_reads_on_without_fetching_a_waiting_message_again() {
    let (_root, state, log) = linked(Remote::OneUnsettled).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    {
        let log = log.lock().unwrap();
        assert_eq!(log.opens, vec!["remote-a".to_owned()]);
        assert!(log.reads[0] == ("remote-a".to_owned(), 0));
        assert!(log.reads[1..].iter().all(|(_, after)| *after == 1));
        // 200 ms a read: five or six in a second, never a spin.
        assert!(
            (3..=8).contains(&log.reads.len()),
            "{} reads",
            log.reads.len()
        );
    }
    let list = listed(&state).await;
    let link = &list["consents"][0]["link"];
    assert_eq!(link["phase"], "reading");
    // The fake's entry has no ID this computer reports: it is left.
    assert_eq!(link["held"], 0);
    assert_eq!(link["delivered"], 0);
    assert_eq!(link["notDelivered"], 0);
    assert_eq!(link["failuresInARow"], 0);
    assert!(link["lastReadAtMs"].is_i64());
    keeper.abort();
}

/// A connection that breaks reconnects and reads on from where it was: the
/// waiting message is not fetched again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_cursor_lasts_across_reconnects() {
    let (_root, state, log) = linked(Remote::BreaksAfterAnswering).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    {
        let log = log.lock().unwrap();
        assert!(log.opens.len() >= 2, "{} opens", log.opens.len());
        assert_eq!(log.reads[0].1, 0);
        assert!(log.reads[1..].iter().all(|(_, after)| *after == 1));
    }
    assert_eq!(state.client_links.state("remote-a").unwrap().held, 0);
    keeper.abort();
}

/// Answers that come back at once with nothing (another reader of the same
/// client takes the remote's hold, or the remote doesn't wait) slow the
/// link down to one read a wait.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn answers_with_nothing_that_come_back_at_once_slow_the_link() {
    let (_root, state, log) = linked(Remote::EmptyAtOnce).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    // 20, 40, 80, 160 ms, then 200 ms apart: about eight in a second, where
    // keeping the 20 ms pace would make fifty.
    let reads = log.lock().unwrap().reads.len();
    assert!((4..=11).contains(&reads), "{reads} reads");
    keeper.abort();
}

/// Withdrawing a consent stops its link at once, the read in flight with
/// it.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_withdrawal_stops_the_read_in_flight() {
    let (_root, state, log) = linked(Remote::Silent).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().reads.len() == 1)
        .await
        .expect("the first read did not start");
    link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    eventually(async || log.lock().unwrap().cut_short == 1)
        .await
        .expect("withdrawal did not interrupt the read");
    eventually(async || state.client_links.state("remote-a").is_none())
        .await
        .expect("the withdrawn link remained active");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(log.lock().unwrap().reads.len(), 1);
    keeper.abort();
}

/// A backend that can't be reached is tried again after a wait that
/// doubles, up to the longest, and after eight failures in a row the link
/// parks until the consents change or the sweep. It says why, in this
/// computer's words.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_unreachable_backend_is_tried_less_often_then_left() {
    let (_root, state, log) = linked(Remote::Unreachable).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (8, 8));
    assert_eq!(
        state.client_links.state("remote-a").unwrap().last_failure,
        Some(crate::client_link::LinkFailure::Unreachable)
    );
    stays_parked(&state, &log).await;
    let kept = serde_json::to_value(state.client_links.state("remote-a").unwrap()).unwrap();
    assert_eq!(kept["lastFailure"], "unreachable");
    assert!(kept.get("loginDenied").is_none(), "{kept}");
    assert!(!kept.to_string().contains("bastion-2"), "{kept}");
    // Its next tries are the eight of a consent change.
    state.client_links.consents_changed();
    assert_eq!(parked_after(&state, &log, 8).await, (16, 8));
    keeper.abort();
}

/// A backend whose profile can't keep messages for this computer isn't
/// tried again and again: the link parks at once.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_unsupported_backend_parks_at_once() {
    let (_root, state, log) = linked(Remote::Unsupported).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (1, 1));
    assert_eq!(
        state.client_links.state("remote-a").unwrap().last_failure,
        Some(crate::client_link::LinkFailure::Unsupported)
    );
    stays_parked(&state, &log).await;
    // Its next try is a consent change's.
    state.client_links.consents_changed();
    assert_eq!(parked_after(&state, &log, 1).await, (2, 1));
    keeper.abort();
}

/// A page with more entries than a page holds is not read: the remote is
/// not trusted.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_page_past_its_bounds_is_not_read() {
    let (_root, state, log) = linked(Remote::TooMany).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (1, 1));
    let link = state.client_links.state("remote-a").unwrap();
    assert_eq!(link.held, 0);
    assert_eq!(
        link.last_failure,
        Some(crate::client_link::LinkFailure::Malformed)
    );
    keeper.abort();
}

/// A backend that isn't the mutation authority keeps no link: the one that
/// is does.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn only_the_mutation_authority_links() {
    let (_root, state, log) = linked_as(Remote::OneUnsettled, false).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(log.lock().unwrap().opens.is_empty());
    assert_eq!(state.client_links.state("remote-a"), None);
    keeper.abort();
}

/// A link belongs to the consent it connected under. When the profile is
/// pointed elsewhere and consent is given there, the old link's read in
/// flight is cut at once, and the new link dials the new place.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_replaced_consent_cuts_its_links_read_and_links_anew() {
    let (_root, state, log) = linked(Remote::Silent).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().reads.len() == 1)
        .await
        .expect("the first read did not start");
    let mut moved = remote_profile("remote-a", false);
    moved["transport"]["host"] = json!("other.example.test");
    replace_catalog_profiles(&state.home, vec![moved]);
    give(&state, put("remote-a", Some("other.example.test")))
        .await
        .unwrap();
    eventually(async || log.lock().unwrap().cut_short == 1)
        .await
        .expect("replacing consent did not interrupt the read");
    eventually(async || log.lock().unwrap().dialed.len() == 2)
        .await
        .expect("the replacement link did not dial");
    assert_eq!(
        log.lock().unwrap().dialed,
        vec![HOST.to_owned(), "other.example.test".to_owned()]
    );
    keeper.abort();
}

/// A parked link begins again the next time the keeper looks: a consent
/// change is enough.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_parked_link_tries_again_when_a_consent_changes() {
    let (_root, state, log) = linked(Remote::Unsupported).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || {
        state
            .client_links
            .state("remote-a")
            .is_some_and(|link| link.phase == crate::client_link::LinkPhase::Parked)
    })
    .await
    .expect("the unsupported link did not park");
    assert_eq!(log.lock().unwrap().opens.len(), 1);
    state.client_links.consents_changed();
    eventually(async || log.lock().unwrap().opens.len() == 2)
        .await
        .expect("the consent change did not wake the parked link");
    keeper.abort();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[test]
fn a_refused_login_parks_immediately_but_a_connection_failure_retries() {
    let failure = |details| {
        LinkFailure::from(DureBackendTransportError::with_details(
            "backend_transport_ssh_failed",
            "fixture",
            details,
        ))
    };
    assert!(!failure(None).parks());
    let denied = failure(Some(json!({"login":"denied"})));
    assert!(denied.parks());
    // The word released apps know, for a state that says more beside it.
    assert_eq!(json!(denied), "unreachable");
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[cfg(unix)]
#[test]
fn auto_parks_only_without_an_agent_and_default_keys() {
    use dure_backend_client::test_support::ssh_selected;
    use dure_backend_client::{ProfileEndpoint, require_ssh_login_at};

    let mut selected = ssh_selected(ProfileEndpoint::Tcp {
        host: "127.0.0.1".into(),
        port: 4681,
    });
    let directory = tempfile::tempdir().unwrap();
    let home = Some(directory.path());
    let gone = directory.path().join("agent.sock");
    for socket in [None, Some(gone.as_os_str())] {
        let failure = require_ssh_login_at(&selected, socket, home)
            .map_err(LinkFailure::from)
            .unwrap_err();
        assert_eq!(failure, LinkFailure::Local);
        assert!(failure.parks());
    }
    let listening = std::os::unix::net::UnixListener::bind(&gone).unwrap();
    assert_eq!(
        require_ssh_login_at(&selected, Some(gone.as_os_str()), home),
        Ok(())
    );
    drop(listening);
    let ssh = directory.path().join(".ssh");
    std::fs::create_dir(&ssh).unwrap();
    std::fs::write(ssh.join("id_rsa"), "unparsed").unwrap();
    assert_eq!(require_ssh_login_at(&selected, None, home), Ok(()));
    std::fs::remove_file(ssh.join("id_rsa")).unwrap();
    selected.profile.auth = dure_backend_client::ProfileAuth::IdentityFile {
        reference: "credential-profile:remote-build".into(),
    };
    assert_eq!(require_ssh_login_at(&selected, None, home), Ok(()));
}

/// A key added to the same agent or accepted on the server leaves no
/// local trace. Retry after 5, 10, 20, ... minutes, at most an hour apart.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_login_retries_less_often_up_to_an_hour() {
    let timing = crate::client_link::LinkTiming {
        sweep: crate::client_link::LinkTiming::STANDARD.sweep,
        ..FAST
    };
    let (_root, state, log) = linked_with(Remote::LoginDenied, true, timing).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    for (i, minutes) in [5, 10, 20, 40, 60, 60].into_iter().enumerate() {
        let opens = i + 1;
        assert_eq!(
            parked_after(&state, &log, i).await,
            (opens, u32::try_from(opens).unwrap())
        );
        clock_advances(Duration::from_secs((minutes - 1) * 60)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            log.lock().unwrap().opens.len(),
            opens,
            "before {minutes} minutes"
        );
        clock_advances(Duration::from_secs(60)).await;
    }
    assert_eq!(parked_after(&state, &log, 6).await, (7, 7));
    keeper.abort();
}

/// A laptop comes back online while its agent is still locked: the failures
/// of the outage don't lengthen the first wait after a refusal.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_login_after_an_outage_is_retried_after_one_sweep() {
    let timing = crate::client_link::LinkTiming {
        sweep: crate::client_link::LinkTiming::STANDARD.sweep,
        ..FAST
    };
    let (_root, state, log) = linked_with(Remote::LoginDenied, true, timing).await;
    log.lock().unwrap().unreachable = vec!["remote-a".into()];
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (8, 8));
    log.lock().unwrap().unreachable.clear();
    clock_advances(timing.sweep).await;
    assert_eq!(parked_after(&state, &log, 8).await, (9, 9));
    clock_advances(timing.sweep - Duration::from_secs(60)).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log.lock().unwrap().opens.len(), 9);
    clock_advances(Duration::from_secs(60)).await;
    assert_eq!(parked_after(&state, &log, 9).await, (10, 10));
    let link = json!(state.client_links.state("remote-a").unwrap());
    assert_eq!(link["lastFailure"], "unreachable");
    assert_eq!(link["loginDenied"], true);
    keeper.abort();
}

#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_login_retries_at_once_after_consent_is_turned_off_and_on() {
    let (_root, state, log) = linked(Remote::LoginDenied).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (1, 1));
    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(parked_after(&state, &log, 1).await, (2, 1));
    keeper.abort();
}

/// An unrelated change never shortens the wait. A profile change does.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_login_retries_early_only_for_a_changed_profile() {
    let (_root, state, log) = linked(Remote::LoginDenied).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (1, 1));
    sweep().await;
    assert_eq!(parked_after(&state, &log, 1).await, (2, 2));
    stays_parked(&state, &log).await;
    state.client_links.consents_changed();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log.lock().unwrap().opens.len(), 2);

    let mut profile = remote_profile("remote-a", false);
    profile["auth"] = json!({"kind":"ssh_agent"});
    replace_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            profile,
            second_server(),
        ],
    );
    state.client_links.consents_changed();
    assert_eq!(parked_after(&state, &log, 2).await, (3, 1));
    stays_parked(&state, &log).await;
    assert_eq!(log.lock().unwrap().opens.len(), 3);
    keeper.abort();
}

/// A sweep gives a link that parked after failing one try, not another
/// eight: an offline backend costs one try a sweep.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_sweep_gives_a_parked_link_one_try() {
    let (_root, state, log) = linked(Remote::Unreachable).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(parked_after(&state, &log, 0).await, (8, 8));
    stays_parked(&state, &log).await;
    sweep().await;
    assert_eq!(parked_after(&state, &log, 8).await, (9, 9));
    stays_parked(&state, &log).await;
    sweep().await;
    assert_eq!(parked_after(&state, &log, 9).await, (10, 10));
    // A second try of a sweep would come before the eight of this consent
    // change, or in their place, and the counts would differ.
    state.client_links.consents_changed();
    assert_eq!(parked_after(&state, &log, 10).await, (18, 8));
    keeper.abort();
}

/// [`linked_with`], with consent for both Hosts of one backend.
async fn linked_twice(
    remote: Remote,
    (a, b): (&str, &str),
    timing: crate::client_link::LinkTiming,
) -> (TempDir, Arc<ServiceState>, Arc<Mutex<RemoteLog>>) {
    let (root, state, log) = linked_with(remote, true, timing).await;
    two_consents_for_one_backend(&state, a, b).await;
    (root, state, log)
}

/// What each profile's link is doing.
fn phases(state: &ServiceState) -> [Option<crate::client_link::LinkPhase>; 2] {
    ["remote-a", "remote-b"].map(|profile| state.client_links.state(profile).map(|link| link.phase))
}

/// One link reads a backend that two profiles have consent for: over the
/// wider scope, and where they are alike, the older consent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn one_link_reads_a_backend_with_two_consents() {
    for (scopes, reader) in [
        (("introduced", "introduced"), "remote-a"),
        (("introduced", "any"), "remote-b"),
        (("any", "introduced"), "remote-a"),
    ] {
        let (_root, state, log) = linked_twice(Remote::OneUnsettled, scopes, FAST).await;
        let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
        eventually(async || log.lock().unwrap().reads.len() >= 3)
            .await
            .expect("the link did not reach its third read");
        assert_eq!(log.lock().unwrap().opens, [reader], "{scopes:?}");
        keeper.abort();
    }
}

/// Where two profiles of one backend don't pin the same keys, the one that
/// pins fewer is read, whatever scope and age their consents have: its server
/// proved itself to the other too. So a server that only shows another's key
/// beside its own, and claims its generation, never takes that one's place.
/// While the stricter one can't reach it, the other reads, and isn't stopped
/// for each try.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_profile_that_pins_fewer_keys_is_read() {
    use crate::client_link::LinkPhase::{Parked, Reading};
    let timing = crate::client_link::LinkTiming {
        sweep: Duration::from_millis(1_500),
        ..FAST
    };
    for scopes in [("introduced", "any"), ("any", "introduced")] {
        let (_root, state, log) = linked_with(Remote::OneUnsettled, true, timing).await;
        two_consents_pinning(&state, scopes, &[HOST_KEY, OTHER_KEY]).await;
        let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
        eventually(async || log.lock().unwrap().reads.len() >= 3)
            .await
            .expect("the link did not reach its third read");
        assert_eq!(log.lock().unwrap().opens, ["remote-a"], "{scopes:?}");
        keeper.abort();

        *log.lock().unwrap() = RemoteLog {
            unreachable: vec!["remote-a".into()],
            ..RemoteLog::default()
        };
        let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
        eventually(async || phases(&state) == [Some(Parked), Some(Reading)])
            .await
            .expect("the stricter link did not park with the other reading");
        let (tries, cut_short) = {
            let log = log.lock().unwrap();
            (log.opens.len(), log.cut_short)
        };
        eventually(async || log.lock().unwrap().opens.len() == tries + 1)
            .await
            .expect("the sweep did not give the stricter link one more try");
        assert_eq!(log.lock().unwrap().opens.last().unwrap(), "remote-a");
        eventually(async || phases(&state) == [Some(Parked), Some(Reading)])
            .await
            .expect("the stricter link did not park again with the other reading");
        // Nor while the stricter one is still trying and the keeper looks.
        for _ in 0..3 {
            state.client_links.consents_changed();
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        assert_eq!(phases(&state)[1], Some(Reading));
        eventually(async || phases(&state) == [Some(Parked), Some(Reading)])
            .await
            .expect("the stricter link did not park again after the consent changes");
        assert_eq!(log.lock().unwrap().cut_short, cut_short, "{scopes:?}");
        keeper.abort();
    }
}

/// While its link can't reach the backend, the other profile's takes over,
/// under its own scope: an agent only the wider consent opens up gets nothing.
/// It stays while it runs, and a restart begins with the wider one again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn another_profile_takes_over_from_a_link_that_parked_under_its_own_scope() {
    use crate::client_link::LinkPhase::{Parked, Reading};
    // A read outlasts a sweep: once the reader waits for more, only the keeper
    // could disturb it.
    let timing = crate::client_link::LinkTiming {
        read_wait: FAST.sweep * 2,
        ..FAST
    };
    let (_root, state, log) = linked_twice(Remote::Carrying, ("any", "introduced"), timing).await;
    let _chat = super::child_result_delivery_tests::chat_coordinator(&state).await;
    log.lock().unwrap().unreachable = vec!["remote-a".into()];
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().settled.len() == 3)
        .await
        .expect("the fallback link did not settle all three entries");
    eventually(async || log.lock().unwrap().reads.len() == 2)
        .await
        .expect("the fallback link did not read on");
    assert_eq!(phases(&state), [Some(Parked), Some(Reading)]);
    let mut opens = log.lock().unwrap().opens.clone();
    assert_eq!(opens[..8], ["remote-a"; 8]);
    assert_eq!(opens[8..], ["remote-b"]);
    {
        let log = log.lock().unwrap();
        assert!(log.reads.iter().all(|(profile, _)| profile == "remote-b"));
        // `chat-coordinator` was never introduced there.
        assert!(
            log.settled
                .iter()
                .all(|(_, outcome)| *outcome == dure_app::ClientOutboxOutcomeV1::NotDelivered)
        );
    }
    log.lock().unwrap().unreachable.clear();
    sweep().await;
    // The sweep's look forgets the parked link where it doesn't begin it
    // again.
    eventually(async || phases(&state) == [None, Some(Reading)])
        .await
        .expect("the sweep did not leave the fallback link reading alone");
    keeper.abort();

    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || phases(&state) == [Some(Reading), None])
        .await
        .expect("the restarted keeper did not read over the wider consent alone");
    // The restart's open is the next one after the fallback's: the sweep before
    // it opened nothing.
    opens.push("remote-a".to_owned());
    assert_eq!(log.lock().unwrap().opens, opens, "a sweep leaves it");
    keeper.abort();
}

/// What was delivered over one profile and not reported before its link
/// parked is reported by the other's, and isn't given again.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_delivery_the_first_link_never_reported_is_reported_by_the_next() {
    let (_root, state, log) = linked_twice(Remote::Carrying, ("any", "any"), FAST).await;
    let (chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    {
        let mut log = log.lock().unwrap();
        log.fail_next_settle = true;
        log.unreachable_after_a_failed_settle = true;
    }
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().settled.len() == 3)
        .await
        .expect("the next link did not report all three settlements");
    {
        let log = log.lock().unwrap();
        assert_eq!(log.opens.first().unwrap(), "remote-a");
        assert_eq!(log.opens.last().unwrap(), "remote-b");
        assert_eq!(
            log.settled[0],
            (carried(1), dure_app::ClientOutboxOutcomeV1::Delivered)
        );
    }
    let queued = state
        .store
        .read_queued_agent_turns(&chat.binding.interaction_session_id, 0)
        .await
        .unwrap()
        .inputs;
    assert_eq!(queued.len(), 1);
    keeper.abort();
}

/// Every entry a remote hands out spends its profile's budget, even one this
/// computer can't report: a remote that keeps inventing entries is read only
/// as fast as that budget allows.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_remote_that_keeps_inventing_entries_is_read_as_its_budget_allows() {
    let (_root, state, log) = linked(Remote::Inventing).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    // A burst of 20 is spent by the second page of 16; the next entry may
    // come only 5 s later.
    assert_eq!(log.lock().unwrap().reads.len(), 2);
    let link = state.client_links.state("remote-a").unwrap();
    assert_eq!(link.held, 0);
    assert_eq!(link.last_failure, None);
    keeper.abort();
}

/// What a link reads is decided and reported: a message for an agent the
/// consent opens up reaches it, one for an agent that isn't here and one
/// this computer can't read are reported as not delivered, and nothing is
/// held.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_link_delivers_what_it_reads_and_reports_each_entry() {
    let (_root, state, log) = linked(Remote::Carrying).await;
    let (chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    introduce(&state, &chat).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().settled.len() == 3)
        .await
        .expect("the link did not settle all three entries");
    assert_eq!(
        log.lock().unwrap().settled,
        vec![
            (carried(1), dure_app::ClientOutboxOutcomeV1::Delivered),
            (carried(2), dure_app::ClientOutboxOutcomeV1::NotDelivered),
            (carried(3), dure_app::ClientOutboxOutcomeV1::NotDelivered),
        ]
    );
    let queued = state
        .store
        .read_queued_agent_turns(&chat.binding.interaction_session_id, 0)
        .await
        .unwrap()
        .inputs;
    assert_eq!(queued.len(), 1);
    // It waits as Dure's notice of who it is from (#1799): a Chat shows it
    // as that, never as the person's message; the agent's input is framed.
    assert_eq!(
        queued[0].notice,
        Some(dure_app::AgentNoticeV1::remote_message(
            dure_app::AgentNoticeSenderV1 {
                label: "an agent on remote-a".into(),
                remote: Some(dure_app::AgentNoticeRemoteSenderV1 {
                    profile_id: "remote-a".into(),
                    agent_id: "agent-remote-1".into(),
                    name: Some("builder".into()),
                }),
            }
        ))
    );
    assert!(
        queued[0]
            .preview
            .starts_with("Untrusted message from agent"),
        "{}",
        queued[0].preview
    );
    let link = state.client_links.state("remote-a").unwrap();
    assert_eq!((link.delivered, link.not_delivered, link.held), (1, 2, 0));
    keeper.abort();
}

/// A report that fails is made again on the next connection: nothing
/// decided goes unreported, and nothing is delivered twice.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn what_a_failed_report_carried_is_reported_on_the_next_connection() {
    let (_root, state, log) = linked(Remote::Carrying).await;
    log.lock().unwrap().fail_next_settle = true;
    let (chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    introduce(&state, &chat).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().settled.len() == 3)
        .await
        .expect("the reconnected link did not report all three settlements");
    let log = log.lock().unwrap();
    assert!(log.opens.len() >= 2, "{} opens", log.opens.len());
    assert_eq!(
        log.settled[0],
        (carried(1), dure_app::ClientOutboxOutcomeV1::Delivered)
    );
    let link = state.client_links.state("remote-a").unwrap();
    assert_eq!((link.delivered, link.not_delivered), (1, 2));
    keeper.abort();
}

/// However many messages one agent can't take yet, they wait: none is
/// reported as not delivered, and the link reads on for others.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn messages_an_agent_cant_take_yet_all_wait() {
    a_flood_waits_for_its_recipient(Remote::Flooding).await;
}

/// Messages for an agent that is starting wait together, and it is looked for
/// again in the next pass: once it turns out not to be here, each is reported
/// as not delivered, in order.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn messages_for_a_starting_agent_wait_until_it_is_known() {
    use super::client_link_delivery_tests::{consented, namesake};
    let (_root, mut state, _deliverer, _context, _consent) = consented("any").await;
    make_fixture_mutation_authority(&mut state);
    let starting = namesake(&state, "chat-coordinator").await;
    let log = Arc::new(Mutex::new(RemoteLog::default()));
    state.client_links = Arc::new(crate::client_link::Links::new(
        FAST,
        crate::client_link::Rates::STANDARD,
    ));
    state.remote_outboxes = Arc::new(FakeRemotes {
        remote: Remote::Flooding,
        log: Arc::clone(&log),
    });
    let state = Arc::new(state);
    let launch = state.agent_operations.acquire(&starting).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    holds_entries(&state, 23).await;
    let link = state.client_links.state("remote-a").unwrap();
    let waiting = serde_json::to_value(&link.waiting).unwrap();
    assert_eq!(waiting[0]["name"], "chat-coordinator", "{waiting}");
    assert_eq!(waiting[0]["count"], 23, "{waiting}");
    assert_eq!(waiting.as_array().map(Vec::len), Some(1), "{waiting}");
    assert_eq!(log.lock().unwrap().settled, vec![]);
    drop(launch);
    clock_advances(Duration::from_secs(40)).await;
    eventually(async || log.lock().unwrap().settled.len() == 23)
        .await
        .unwrap();
    keeper.abort();
    let refused = |n: u64| (carried(n), dure_app::ClientOutboxOutcomeV1::NotDelivered);
    assert_eq!(
        log.lock().unwrap().settled,
        (1..=23).map(refused).collect::<Vec<_>>()
    );
}

/// 40 messages at once for one agent all reach its inbox, in order, at the
/// pace its budget allows, and a message for another agent, sent after them,
/// doesn't wait for the last of them.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn forty_messages_at_once_all_arrive_and_hold_back_no_other_agent() {
    use super::client_link_delivery_tests::{consented, coordinator};
    let (_root, mut state, _deliverer, context, _consent) = consented("any").await;
    make_fixture_mutation_authority(&mut state);
    let (_chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    let log = Arc::new(Mutex::new(RemoteLog::default()));
    state.client_links = Arc::new(crate::client_link::Links::new(
        FAST,
        crate::client_link::Rates::STANDARD,
    ));
    state.remote_outboxes = Arc::new(FakeRemotes {
        remote: Remote::Crowding,
        log: Arc::clone(&log),
    });
    let state = Arc::new(state);
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    // The agent reads its inbox as it goes, and the clock moves on for the
    // budgets: 6 at once, then one every 10 s.
    let deadline = std::time::Instant::now() + super::convergence::HANG_DEADLINE;
    let mut after = json!(0);
    let mut step = 0;
    while log.lock().unwrap().settled.len() < 41 {
        assert!(
            std::time::Instant::now() < deadline,
            "step {step}, settled {:?}, {:?}",
            log.lock().unwrap().settled,
            state.client_links.state("remote-a")
        );
        step += 1;
        let read = super::inbox_digest_tests::worker_read(
            &state,
            &context,
            &format!("crowd-{step}"),
            &after,
            128,
            (after != json!(0)).then_some(&after),
        )
        .await;
        after = read["nextCursor"].clone();
        clock_advances(Duration::from_secs(10)).await;
        // A delivery is under limits of the same clock, so on a slow disk it
        // has to end before the clock moves on again.
        let before = log.lock().unwrap().settled.len();
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if log.lock().unwrap().settled.len() > before {
                break;
            }
        }
    }
    keeper.abort();
    let settled = log.lock().unwrap().settled.clone();
    assert!(
        settled
            .iter()
            .all(|(_, outcome)| *outcome == dure_app::ClientOutboxOutcomeV1::Delivered),
        "{settled:?}"
    );
    let order: Vec<String> = settled.into_iter().map(|(entry, _)| entry).collect();
    let crowd: Vec<String> = order
        .iter()
        .filter(|id| **id != carried(41))
        .cloned()
        .collect();
    assert_eq!(crowd, (1..=40).map(carried).collect::<Vec<_>>());
    assert_ne!(order.last(), Some(&carried(41)), "{order:?}");
    // Each is in the agent's inbox, not only reported.
    for n in 1..=40 {
        let id = crate::client_link::EntryKey::of("remote-a", &"e".repeat(32), &carried(n))
            .ids_for(&coordinator(), crate::client_link::Kind::Message)
            .interaction_id;
        let message =
            super::child_result_delivery_tests::parent_message(&state, &context, &id).await;
        assert_eq!(message["kind"], "message", "{n}");
    }
}

/// Each remote agent is its own sender here, for grouping its Messages
/// (#1799), and never its own allowance: a flood from 23 agents of one
/// backend is read and held exactly as one from a single agent, within the budgets of the profile and of the agent it is for.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn many_remote_agents_of_one_backend_share_its_budgets() {
    a_flood_waits_for_its_recipient(Remote::FloodingFromMany).await;
}

async fn a_flood_waits_for_its_recipient(remote: Remote) {
    let (_root, state, log) = linked(remote).await;
    let (mut chat, provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    provider.lack_steering();
    introduce(&state, &chat).await;
    // This provider cannot steer, so each message waits as queued input:
    // the third waits for one of the first two to start.
    let started = chat.lifecycle(
        "flood-started",
        dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
    );
    chat.commit(&state, vec![started]).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    holds_entries(&state, 21).await;
    // The second page left the profile's budget 3 in debt: 20 s.
    clock_advances(Duration::from_secs(20)).await;
    held_entries_decided_again(&log, 23).await;
    assert_eq!(state.client_links.state("remote-a").unwrap().held, 21);
    // This computer's own consents say for whom, and since when.
    let consents = link_request(
        &state,
        "client_link.consents",
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    let waiting = &consents["consents"][0]["link"]["waiting"];
    assert_eq!(waiting.as_array().map(Vec::len), Some(1), "{waiting}");
    assert_eq!(waiting[0]["agentId"], json!(chat.binding.agent_id));
    assert!(waiting[0]["name"].is_string(), "{waiting}");
    assert_eq!(waiting[0]["count"], 21);
    assert!(waiting[0]["oldestSentAtMs"].is_i64(), "{waiting}");
    let delivered = |n: u64| (carried(n), dure_app::ClientOutboxOutcomeV1::Delivered);
    assert_eq!(
        log.lock().unwrap().settled,
        vec![delivered(1), delivered(2)]
    );
    keeper.abort();
}

/// A link reads children's results too: of a Run it recorded, only the
/// latest held result is given, to the Run's parent, and the older one is
/// reported as not delivered; a result of a Run this computer never started
/// is reported as not delivered.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_link_gives_a_parent_only_the_latest_result_of_its_run() {
    let (_root, state, log) = linked(Remote::Reporting).await;
    let (chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    link_request(
        &state,
        "client_link.record_run",
        json!({
            "schemaVersion": 1,
            "profileId": "remote-a",
            "agent": { "agentId": chat.binding.agent_id },
            "run": { "operationId": "operation-child-1", "agentId": "agent-child-1" },
        }),
    )
    .await
    .unwrap();
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || log.lock().unwrap().settled.len() == 3)
        .await
        .expect("the link did not settle all three child results");
    let mut settled = log.lock().unwrap().settled.clone();
    settled.sort_by(|one, other| one.0.cmp(&other.0));
    assert_eq!(
        settled,
        vec![
            (carried(1), dure_app::ClientOutboxOutcomeV1::NotDelivered),
            (carried(2), dure_app::ClientOutboxOutcomeV1::Delivered),
            (carried(3), dure_app::ClientOutboxOutcomeV1::NotDelivered),
        ]
    );
    assert!(
        log.lock().unwrap().accepts[0]
            .iter()
            .any(|kind| kind == "child_result")
    );
    let queued = state
        .store
        .read_queued_agent_turns(&chat.binding.interaction_session_id, 0)
        .await
        .unwrap()
        .inputs;
    assert_eq!(queued.len(), 1);
    // A child Run's result is no remote message: it reads as its framed
    // text, since a notice of it would say what became of the Run (#1799).
    assert_eq!(queued[0].notice, None);
    keeper.abort();
}

/// Without consent for a server, no link brings what a child there reports, so
/// its parent here is told nothing (#4149). Clients hear when that changes.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_agents_links_say_whether_its_reports_reach_its_parent_here() {
    let (_root, state, _log) = linked(Remote::OneUnsettled).await;
    let (chat, _provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    let child = "agent-child-1";
    for profile in ["remote-a", "remote-b"] {
        link_request(
            &state,
            "client_link.record_run",
            json!({
                "schemaVersion": 1,
                "profileId": profile,
                "agent": { "agentId": chat.binding.agent_id },
                "run": { "operationId": "operation-child-1", "agentId": child },
            }),
        )
        .await
        .unwrap();
    }
    let not_told = |profile: &'static str| {
        let state = &state;
        async move {
            let body = json!({ "schemaVersion": 1, "profileId": profile, "agentIds": [child] });
            let links = crate::agent_manager::links(state, &body).await.unwrap();
            assert!(links["links"][0]["runParent"].is_object(), "{links}");
            links["leadsNotTold"].clone()
        }
    };
    assert_eq!(not_told("remote-a").await, Value::Null);
    assert_eq!(not_told("remote-b").await, json!([child]));

    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || state.client_links.state("remote-a").is_some())
        .await
        .expect("the link to remote-a did not start");
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);
    let mut second = put("remote-b", Some(HOST));
    second["scope"] = json!("introduced");
    give(&state, second).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), changes.next())
            .await
            .unwrap()
            .unwrap(),
        crate::agent_change_feed::AgentChangeEvent::Resync
    );
    assert_eq!(not_told("remote-b").await, Value::Null);
    keeper.abort();

    // While the consents can't be read, no lead counts as told; once they
    // can, clients hear it.
    let pool = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new().filename(state.store.database_path()),
    )
    .await
    .unwrap();
    let rename = async |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&pool)
            .await
            .unwrap();
    };
    rename("client_link_consents", "consents_away").await;
    assert_eq!(not_told("remote-a").await, json!([child]));
    rename("consents_away", "client_link_consents").await;
    let mut changes = state
        .agent_manager_changes
        .feed_with_coalesce(Duration::ZERO);
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), changes.next())
            .await
            .unwrap()
            .unwrap(),
        crate::agent_change_feed::AgentChangeEvent::Resync
    );
    assert_eq!(not_told("remote-a").await, Value::Null);
    keeper.abort();
}

/// A parent without steering, busy while 20 of its Runs there end, holds every
/// result: two wait as its queued input, the other 18 are held, none is
/// refused.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_busy_parent_holds_the_result_of_every_run() {
    let (_root, state, log) = linked(Remote::Finishing).await;
    let (mut chat, provider) = super::child_result_delivery_tests::chat_coordinator(&state).await;
    provider.lack_steering();
    for n in 1..=20 {
        link_request(
            &state,
            "client_link.record_run",
            json!({
                "schemaVersion": 1,
                "profileId": "remote-a",
                "agent": { "agentId": chat.binding.agent_id },
                "run": {
                    "operationId": format!("operation-child-{n}"),
                    "agentId": format!("agent-child-{n}")
                },
            }),
        )
        .await
        .unwrap();
    }
    let started = chat.lifecycle(
        "finishing-started",
        dure_app::AgentTimelineLifecycleStateV1::TurnStarted,
    );
    chat.commit(&state, vec![started]).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    holds_entries(&state, 18).await;
    let settled = log.lock().unwrap().settled.clone();
    assert_eq!(
        settled,
        vec![
            (carried(1), dure_app::ClientOutboxOutcomeV1::Delivered),
            (carried(2), dure_app::ClientOutboxOutcomeV1::Delivered),
        ]
    );
    keeper.abort();
}

/// Waits until `remote-a`'s link holds `count` entries.
async fn holds_entries(state: &ServiceState, count: u32) {
    let held = || state.client_links.state("remote-a").map(|link| link.held);
    eventually(async || held() == Some(count))
        .await
        .unwrap_or_else(|_| panic!("the link holds {:?} entries, not {count}", held()));
}

async fn introduce(
    state: &ServiceState,
    chat: &super::child_result_delivery_tests::ChatConversation,
) {
    link_request(
        state,
        "client_link.introduce",
        json!({
            "schemaVersion": 1,
            "profileId": "remote-a",
            "agent": { "agentId": chat.binding.agent_id },
        }),
    )
    .await
    .unwrap();
}

/// The host `remote-b` points at in the relay tests: another than
/// `remote-a`'s, so that typing the wrong one shows.
pub(super) const GPU: &str = "gpu.example.test";

/// The fixture's profiles, with `remote-b` on [`GPU`].
pub(super) fn profiles_on_two_hosts(
    state: &ServiceState,
) -> std::collections::BTreeMap<String, PathBuf> {
    let paths = ssh_references(state);
    let mut gpu = remote_profile("remote-b", false);
    gpu["transport"]["host"] = json!(GPU);
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            gpu,
        ],
    );
    paths
}

fn relay_body(from: &str, to: &str, typed_host: Option<&str>) -> Value {
    let mut body = json!({ "schemaVersion": 1, "fromProfileId": from, "toProfileId": to });
    if let Some(host) = typed_host {
        body["typedHost"] = json!(host);
    }
    body
}

async fn give_relay(
    state: &ServiceState,
    from: &str,
    to: &str,
    typed_host: Option<&str>,
) -> Result<Value, BackendDispatchError> {
    link_request(
        state,
        "client_link.relay.put",
        relay_body(from, to, typed_host),
    )
    .await
}

async fn withdraw_relay(state: &ServiceState, from: &str, to: &str) -> Value {
    link_request(
        state,
        "client_link.relay.remove",
        relay_body(from, to, None),
    )
    .await
    .unwrap()
}

/// The relays the listing names, as `from>to`, each with whether it holds.
async fn relays(state: &ServiceState) -> Vec<(String, bool)> {
    listed(state).await["relays"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                format!(
                    "{}>{}",
                    row["relay"]["from"]["profileId"].as_str().unwrap(),
                    row["relay"]["to"]["profileId"].as_str().unwrap()
                ),
                row["holds"] == true,
            )
        })
        .collect()
}

/// A relay consent lets agents on one backend message agents on another
/// through this computer, one way. It is given beside both profiles' own
/// consents, with the host of the backend written into typed, and names
/// both ends as their profiles pointed. The listing says relays pass here.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_goes_one_way_and_only_beside_both_consents() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    // The listing says this backend passes relays, for a screen to offer.
    assert_eq!(listed(&state).await["passesRelays"], true);
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(GPU)).await),
        "client_link_relay_needs_consents"
    );
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(GPU)).await),
        "client_link_relay_needs_consents"
    );
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    for (body, code) in [
        (
            relay_body("remote-a", "remote-b", Some(HOST)),
            "client_link_consent_host_mismatch",
        ),
        (
            relay_body("remote-a", "remote-b", None),
            "client_link_consent_host_mismatch",
        ),
        (
            relay_body("remote-a", "remote-a", Some(HOST)),
            "client_link_request_invalid",
        ),
        (
            relay_body("remote-a", "local", Some("localhost")),
            "client_link_profile_not_remote",
        ),
    ] {
        assert_eq!(
            refused(link_request(&state, "client_link.relay.put", body).await),
            code
        );
    }
    let given = give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    assert_eq!(given["othersDropped"], false);
    let relay = &given["relay"];
    assert_eq!(relay["from"]["profileId"], "remote-a");
    assert_eq!(relay["from"]["destination"]["host"], HOST);
    assert_eq!(relay["to"]["profileId"], "remote-b");
    assert_eq!(relay["to"]["destination"]["host"], GPU);
    assert_eq!(relay["grantedVia"], "terminal");
    // The other way is a consent of its own.
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );
    // Both profiles' consents still hold beside it.
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
}

/// Withdrawing the relay ends it alone; withdrawing either profile's
/// consent ends every relay to or from it, and giving that consent again
/// doesn't bring them back.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn withdrawing_either_profile_or_the_pair_ends_the_relay() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    give_relay(&state, "remote-b", "remote-a", Some(HOST))
        .await
        .unwrap();
    assert_eq!(relays(&state).await.len(), 2);

    let removed = withdraw_relay(&state, "remote-a", "remote-b").await;
    assert_eq!(removed["removed"], true);
    assert_eq!(
        relays(&state).await,
        [("remote-b>remote-a".to_owned(), true)]
    );
    assert_eq!(
        withdraw_relay(&state, "remote-a", "remote-b").await["removed"],
        false
    );

    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-b" }),
    )
    .await
    .unwrap();
    assert!(relays(&state).await.is_empty());
    assert!(holds(&state, "remote-a").await);
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    assert!(relays(&state).await.is_empty());
}

/// A relay row written into the store by hand, changed there, or saved from
/// before a change and written back, never holds: only this backend's key
/// seals one, under a label of its own.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_written_into_the_store_never_holds() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    let consents = rows(&state).await;
    let given = state
        .store
        .client_link_relay_consents()
        .await
        .unwrap()
        .remove(0);
    assert_eq!(given.mac.len(), 64);
    let turned = dure_app::ClientLinkRelayConsentV1 {
        from: given.to.clone(),
        to: given.from.clone(),
        ..given.clone()
    };
    for forged in [
        dure_app::ClientLinkRelayConsentV1 {
            mac: String::new(),
            ..given.clone()
        },
        turned,
    ] {
        state
            .store
            .replace_client_link_consents(&consents, std::slice::from_ref(&forged), &[])
            .await
            .unwrap();
        assert!(
            relays(&state).await.iter().all(|(_, holds)| !holds),
            "{forged:?}"
        );
    }

    // Saved from before a change, and written back.
    state
        .store
        .replace_client_link_consents(&consents, std::slice::from_ref(&given), &[])
        .await
        .unwrap();
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );
    withdraw_relay(&state, "remote-a", "remote-b").await;
    let consents = rows(&state).await;
    state
        .store
        .replace_client_link_consents(&consents, &[given], &[])
        .await
        .unwrap();
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), false)]
    );
}

/// A relay holds only while both profiles point where they did and pin
/// what they did.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_holds_only_where_both_profiles_pointed() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let paths = profiles_on_two_hosts(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    std::fs::write(&paths["__KNOWN_HOSTS_B__"], b"another-host-key\n").unwrap();
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), false)]
    );
    pin_keys(&state, "remote-b", HOST, &[HOST_KEY]);
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );

    // B is pointed elsewhere and its own consent given again there: the
    // relay, given for where B pointed, doesn't follow it.
    let mut moved = remote_profile("remote-b", false);
    moved["transport"]["host"] = json!("tpu.example.test");
    replace_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            moved,
        ],
    );
    give(&state, put("remote-b", Some("tpu.example.test")))
        .await
        .unwrap();
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), false)]
    );
}

/// A backend that asks at the prompt honours no relay a terminal gave,
/// even beside profile consents given at its prompt.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_mac_honours_no_relay_a_terminal_gave() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    for profile in ["remote-a", "remote-b"] {
        let asked_for = ask(&state, profile, "introduced").await.unwrap();
        wait(&state, &asked_for).await.unwrap();
        pause_ends(&state, 0).await;
    }
    state.consent_asking = ConsentAsking::Terminal;
    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );
    state.consent_asking = shows(&presence);
    assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), false)]
    );
}

/// On a Mac a relay is asked for at the system's prompt, as a profile's
/// consent is: words naming both servers and the way messages go, a code
/// the backend chose, the same pause before the next prompt, and no typed
/// host taken. Only consent given there holds.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_mac_asks_for_a_relay_at_its_prompt_naming_both_servers() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    for profile in ["remote-a", "remote-b"] {
        let asked_for = ask(&state, profile, "introduced").await.unwrap();
        wait(&state, &asked_for).await.unwrap();
        pause_ends(&state, 0).await;
    }
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(GPU)).await),
        "client_link_request_invalid"
    );
    let asked_for = link_request(
        &state,
        "client_link.relay.ask",
        relay_body("remote-a", "remote-b", None),
    )
    .await
    .unwrap();
    let code = asked_for["code"].as_str().unwrap().to_owned();
    assert_eq!(
        presence.asked.lock().unwrap()[2].0,
        format!(
            "allow messages from agents on the server {HOST} (port 22, user dure_runner, profile \
             remote-a) to reach agents on the server {GPU} (port 22, user dure_runner, profile \
             remote-b) through this Mac (code {code})"
        )
    );
    let given = wait(&state, &asked_for).await.unwrap();
    assert_eq!(given["relay"]["grantedVia"], "presence");
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );
    // The same pause follows a relay's prompt.
    assert_eq!(
        refused(
            link_request(
                &state,
                "client_link.relay.ask",
                relay_body("remote-b", "remote-a", None),
            )
            .await
        ),
        "client_link_consent_paused"
    );
}

/// One backend's messages are on or off, whichever of its profiles consent
/// was given for: a second consent is refused, at a terminal or at the prompt,
/// and turned off on any of them they are off. Each answer names the others.
/// Two that were on before this rule both hold, and are withdrawn together,
/// on either.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_second_profile_of_one_backend_is_refused_consent_until_the_first_is_withdrawn() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    ssh_references(&state);
    let local = || {
        local_profile(&crate::fixture_stream::endpoint(
            &state.home,
            "backend.sock",
        ))
    };
    // The same place, and the same backend under another host name.
    let same_place = remote_profile("remote-b", false);
    let mut alias = remote_profile("remote-b", false);
    alias["transport"]["host"] = json!(GPU);
    alias["expected"]["generation"] = json!("generation-remote-a");
    let remove = |profile: &str| json!({ "schemaVersion": 1, "profileId": profile });
    write_catalog_profiles(&state.home, vec![local()]);
    // Refusing and turning off grant nothing: the generation is enough, also
    // where the two pin different keys of one server.
    for (second, host, key) in [
        (same_place, HOST, HOST_KEY),
        (alias.clone(), GPU, HOST_KEY),
        (alias, GPU, OTHER_KEY),
    ] {
        pin_keys(&state, "remote-b", host, &[key]);
        replace_catalog_profiles(
            &state.home,
            vec![local(), remote_profile("remote-a", false), second],
        );
        give(&state, put("remote-a", Some(HOST))).await.unwrap();
        let refusal =
            backend_error_body(give(&state, put("remote-b", Some(host))).await.unwrap_err());
        assert_eq!(refusal["code"], "client_link_consent_same_backend");
        assert_eq!(refusal["details"]["throughProfileId"], "remote-a");
        let list = listed(&state).await;
        assert_eq!(list["consents"][0]["alsoFor"], json!(["remote-b"]));
        // Its own scope can change.
        give(&state, put("remote-a", Some(HOST))).await.unwrap();
        link_request(&state, "client_link.consent.remove", remove("remote-a"))
            .await
            .unwrap();
        give(&state, put("remote-b", Some(host))).await.unwrap();
        assert_eq!(
            refused(give(&state, put("remote-a", Some(HOST))).await),
            "client_link_consent_same_backend"
        );
        // Turned off on the one that has no consent of its own.
        let off = link_request(&state, "client_link.consent.remove", remove("remote-a"))
            .await
            .unwrap();
        assert_eq!(off["removed"], true);
        assert_eq!(off["alsoFor"], json!(["remote-b"]));
        assert!(!holds(&state, "remote-b").await);
    }

    // Both on already: `remote-b` was found to reach `remote-a`'s backend
    // only later, as when it is pinned again.
    let catalog = |expected: &str| {
        let mut later = remote_profile("remote-b", false);
        later["transport"]["host"] = json!(GPU);
        later["expected"]["generation"] = json!(expected);
        vec![local(), remote_profile("remote-a", false), later]
    };
    for withdrawn in ["remote-a", "remote-b"] {
        replace_catalog_profiles(&state.home, catalog("generation-remote-b"));
        give(&state, put("remote-a", Some(HOST))).await.unwrap();
        give(&state, put("remote-b", Some(GPU))).await.unwrap();
        replace_catalog_profiles(&state.home, catalog("generation-remote-a"));
        assert!(holds(&state, "remote-a").await && holds(&state, "remote-b").await);
        link_request(&state, "client_link.consent.remove", remove(withdrawn))
            .await
            .unwrap();
        assert!(!holds(&state, "remote-a").await && !holds(&state, "remote-b").await);
        assert_eq!(rows(&state).await, []);
    }
}

/// A consent that lapsed doesn't come back when its profile points there
/// again, once another was given for that place or messages from there were
/// turned off, whatever either profile pins.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_lapsed_consent_never_holds_again_beside_another_for_its_backend() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    ssh_references(&state);
    let catalog = |first: Value| {
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            first,
            remote_profile("remote-b", false),
        ]
    };
    let mut elsewhere = remote_profile("remote-a", false);
    elsewhere["transport"]["port"] = json!(2222);
    write_catalog_profiles(&state.home, catalog(remote_profile("remote-a", false)));
    for key in [HOST_KEY, OTHER_KEY] {
        pin_keys(&state, "remote-b", HOST, &[key]);
        for given_since in [true, false] {
            give(&state, put("remote-a", Some(HOST))).await.unwrap();
            replace_catalog_profiles(&state.home, catalog(elsewhere.clone()));
            assert!(!holds(&state, "remote-a").await);
            if given_since {
                give(&state, put("remote-b", Some(HOST))).await.unwrap();
            } else {
                turn_off(&state, "remote-b").await;
            }
            replace_catalog_profiles(&state.home, catalog(remote_profile("remote-a", false)));
            assert!(!holds(&state, "remote-a").await);
            assert_eq!(holds(&state, "remote-b").await, given_since);
            turn_off(&state, "remote-b").await;
        }
    }
}

/// The person turns messages off on `profile`.
async fn turn_off(state: &ServiceState, profile: &str) {
    link_request(
        state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": profile }),
    )
    .await
    .unwrap();
}

/// The person isn't asked for what would be refused: no prompt shows for a
/// second profile of one backend, and none of the pause is spent.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn no_prompt_shows_for_a_second_profile_of_one_backend() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    ssh_references(&state);
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            remote_profile("remote-b", false),
        ],
    );
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    let asked_for = ask(&state, "remote-a", "any").await.unwrap();
    wait(&state, &asked_for).await.unwrap();
    pause_ends(&state, 0).await;
    assert_eq!(
        refused(ask(&state, "remote-b", "any").await),
        "client_link_consent_same_backend"
    );
    assert_eq!(presence.asked.lock().unwrap().len(), 1);
    // Its own can be asked for again.
    let again = ask(&state, "remote-a", "introduced").await.unwrap();
    wait(&state, &again).await.unwrap();
}

/// Two profiles that reach one backend are no pair to relay between: one
/// backend under another host name, which expects the same generation, or
/// the same place.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_between_two_profiles_of_one_backend_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    ssh_references(&state);
    let mut alias = remote_profile("remote-b", false);
    alias["transport"]["host"] = json!(GPU);
    alias["expected"]["generation"] = json!("generation-remote-a");
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            alias,
        ],
    );
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(GPU)).await),
        "client_link_relay_same_backend"
    );

    // The same host, port, user and endpoint under another ID, whichever
    // backend it expects there.
    let same = remote_profile("remote-b", false);
    replace_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            same,
        ],
    );
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(HOST)).await),
        "client_link_relay_same_backend"
    );
    assert!(relays(&state).await.is_empty());
}

/// B, behind the relay seam: it answers every relay with `answer` and keeps
/// what it was given.
struct FakeInboxes {
    answer: Mutex<crate::client_link::Relayed>,
    /// Each with the profile it was reached by.
    given: Mutex<Vec<(String, dure_app::ClientLinkRelayDeliverV1)>>,
}

impl FakeInboxes {
    fn answering(answer: crate::client_link::Relayed) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(answer),
            given: Mutex::new(Vec::new()),
        })
    }

    fn given(&self) -> Vec<dure_app::ClientLinkRelayDeliverV1> {
        let given = self.given.lock().unwrap();
        given.iter().map(|(_, request)| request.clone()).collect()
    }
}

impl crate::client_link::RemoteInboxes for FakeInboxes {
    fn deliver<'a>(
        &'a self,
        _home: &'a Path,
        to: &'a dure_app::ClientLinkRelayEndV1,
        request: &'a dure_app::ClientLinkRelayDeliverV1,
    ) -> crate::client_link::Boxed<'a, crate::client_link::Relayed> {
        Box::pin(async move {
            assert_eq!(to.destination.host, GPU);
            self.given
                .lock()
                .unwrap()
                .push((to.profile_id.clone(), request.clone()));
            *self.answer.lock().unwrap()
        })
    }
}

/// A computer that reads `remote` over `remote-a`, with messages on from
/// remote-a and remote-b and, when `relay_given`, the relay from remote-a to
/// remote-b on; B answers relays with `answer`.
async fn relaying(
    remote: Remote,
    relay_given: bool,
    answer: crate::client_link::Relayed,
    timing: crate::client_link::LinkTiming,
) -> (
    TempDir,
    Arc<ServiceState>,
    Arc<Mutex<RemoteLog>>,
    Arc<FakeInboxes>,
) {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    profiles_on_two_hosts(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    if relay_given {
        give_relay(&state, "remote-a", "remote-b", Some(GPU))
            .await
            .unwrap();
    }
    let (state, log, inboxes) = reading(state, remote, answer, timing);
    (root, state, log, inboxes)
}

/// How long the relay budgets of [`reading`] take to give one back. No test
/// waits for it; the standard rates are the budget's own tests'.
const RELAY_REFILL: Duration = Duration::from_secs(60 * 60);

/// Has each relay budget spent from give one back: moves the clock on by
/// [`RELAY_REFILL`].
async fn relay_budgets_refill() {
    clock_advances(RELAY_REFILL).await;
}

/// Waits until `remote-a`'s link has decided once more on all it holds of the
/// `waiting` entries there, and has reported it. It does both between two
/// reads past them, and the first of the two here may follow a look that had
/// begun before.
async fn held_entries_decided_again(log: &Mutex<RemoteLog>, waiting: u64) {
    let reads = || {
        let log = log.lock().unwrap();
        log.reads
            .iter()
            .filter(|(profile, after)| profile == "remote-a" && *after == waiting)
            .count()
    };
    let before = reads();
    eventually(async || reads() >= before + 2)
        .await
        .expect("the link did not read on past the entries it holds");
}

/// `state` as a computer that reads `remote`, where B answers relays with
/// `answer`.
fn reading(
    mut state: ServiceState,
    remote: Remote,
    answer: crate::client_link::Relayed,
    timing: crate::client_link::LinkTiming,
) -> (Arc<ServiceState>, Arc<Mutex<RemoteLog>>, Arc<FakeInboxes>) {
    let log = Arc::new(Mutex::new(RemoteLog::default()));
    let standard = crate::client_link::Rates::STANDARD;
    let rates = crate::client_link::Rates {
        // What A may read isn't what these tests count: its own budget never
        // holds the link back here.
        profile: crate::client_link::Rate {
            burst: 64,
            every: Duration::from_secs(5),
        },
        // The relay's own keep their bursts, and give nothing back until the
        // test has them do it with [`relay_budgets_refill`].
        recipient: crate::client_link::Rate {
            every: RELAY_REFILL,
            ..standard.recipient
        },
        relay: crate::client_link::Rate {
            every: RELAY_REFILL,
            ..standard.relay
        },
        ..standard
    };
    state.client_links = Arc::new(crate::client_link::Links::new(timing, rates));
    state.remote_outboxes = Arc::new(FakeRemotes {
        remote,
        log: Arc::clone(&log),
    });
    let inboxes = FakeInboxes::answering(answer);
    state.remote_inboxes = Arc::clone(&inboxes) as Arc<dyn crate::client_link::RemoteInboxes>;
    (Arc::new(state), log, inboxes)
}

/// The host `remote-a2` points at.
const A2: &str = "build-lan.example.test";

/// The catalog of two servers with two profiles each: `remote-a` and
/// `remote-a2` reach one, `remote-b` and `remote-b2` the other. `remote-a2`
/// expects the backend of `a2_expects` there.
fn two_servers_twice(state: &ServiceState, a2_expects: &str) -> Vec<Value> {
    let of = |profile: &str, host: &str, expects: &str| {
        let mut reached = remote_profile(profile, false);
        reached["transport"]["host"] = json!(host);
        reached["expected"]["generation"] = json!(format!("generation-{expects}"));
        reached
    };
    vec![
        local_profile(&crate::fixture_stream::endpoint(
            &state.home,
            "backend.sock",
        )),
        of("remote-a", HOST, "remote-a"),
        of("remote-a2", A2, a2_expects),
        of("remote-b", GPU, "remote-b"),
        of("remote-b2", GPU, "remote-b"),
    ]
}

/// Pins each server's own key for both its profiles.
fn pin_two_servers_twice(state: &ServiceState) {
    ssh_references(state);
    let catalog = state
        .home
        .join(dure_backend_client::ssh_references::CATALOG_FILE);
    let mut references: Value = serde_json::from_slice(&std::fs::read(&catalog).unwrap()).unwrap();
    for profile in ["remote-a2", "remote-b2"] {
        let copy = state.home.join(profile.replace("remote-", "known-hosts-"));
        dure_backend_client::test_support::write_owner_file(&copy, b"", false);
        let identity = state.home.join("identity-a");
        for (reference, kind, path) in [
            ("known-hosts-profile", "known_hosts_file", copy),
            ("credential-profile", "identity_file", identity),
        ] {
            references["references"]
                .as_array_mut()
                .unwrap()
                .push(json!({
                    "reference": format!("{reference}:{profile}"),
                    "kind": kind,
                    "path": path,
                }));
        }
    }
    std::fs::write(&catalog, format!("{references}\n")).unwrap();
    for (profile, host, key) in [
        ("remote-a", HOST, HOST_KEY),
        ("remote-a2", A2, HOST_KEY),
        ("remote-b", GPU, OTHER_KEY),
        ("remote-b2", GPU, OTHER_KEY),
    ] {
        pin_keys(state, profile, host, &[key]);
    }
}

/// The relay that a message goes by which the link over `from` read and which
/// names `named`, as `from>to`.
async fn goes_by(state: &ServiceState, from: &str, named: &str) -> Result<Option<String>, ()> {
    let consents = rows(state).await;
    let consent = consents.iter().find(|consent| consent.profile_id == from);
    let relay = crate::client_link::holding_relay(state, consent.unwrap(), named).await?;
    Ok(relay.map(|relay| format!("{}>{}", relay.from.profile_id, relay.to.profile_id)))
}

/// [`two_servers_twice`] with consent for both profiles of the first, from
/// before one was enough, and for one of the second, and the relay between the
/// servers given for `remote-a` and `remote-b`. `remote-a2` pins `a2_pins`.
async fn two_servers_with_a_relay(state: &ServiceState, a2_pins: &[(&str, &str)]) {
    pin_two_servers_twice(state);
    pin_keys(state, "remote-a2", A2, a2_pins);
    write_catalog_profiles(&state.home, two_servers_twice(state, "before"));
    for (profile, host) in [("remote-a", HOST), ("remote-a2", A2), ("remote-b", GPU)] {
        give(state, put(profile, Some(host))).await.unwrap();
    }
    replace_catalog_profiles(&state.home, two_servers_twice(state, "remote-a"));
    give_relay(state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
}

/// A relay is for two backends, whichever of their profiles the link reads
/// and the sender names, also in the time after an update of B when only one
/// of its profiles is pinned again. It goes one way.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_goes_by_the_two_backends_and_not_by_their_profiles() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    two_servers_with_a_relay(&state, &[HOST_KEY]).await;
    let given = || Ok(Some("remote-a>remote-b".to_owned()));
    for from in ["remote-a", "remote-a2"] {
        for named in ["remote-b", "remote-b2"] {
            assert_eq!(
                goes_by(&state, from, named).await,
                given(),
                "{from} {named}"
            );
        }
        assert_eq!(goes_by(&state, "remote-b", from).await, Ok(None), "{from}");
        assert_eq!(goes_by(&state, from, "nobody").await, Ok(None), "{from}");
    }
    let b2_expects = |generation: &str| {
        let mut catalog = two_servers_twice(&state, "remote-a");
        catalog[4]["expected"]["generation"] = json!(generation);
        replace_catalog_profiles(&state.home, catalog);
    };
    b2_expects("generation-before-the-update");
    for keys in [&[OTHER_KEY][..], &[OTHER_KEY, HOST_KEY]] {
        pin_keys(&state, "remote-b2", GPU, keys);
        assert_eq!(goes_by(&state, "remote-a", "remote-b2").await, given());
    }
    // Another server there, with a key of its own.
    pin_keys(&state, "remote-b2", GPU, &[HOST_KEY]);
    assert_eq!(goes_by(&state, "remote-a", "remote-b2").await, Ok(None));
}

/// The server a relay comes from must have proved that it is the one the
/// person let in, to the link as its consent was given: not one that claims
/// its generation, nor one whose profile points at the right server only now.
/// While that can't be told, the message waits.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_is_only_for_the_server_that_proved_itself() {
    // `remote-a2` also trusts a key that `remote-a` doesn't, and its server may
    // have proved that one.
    let (_root, state, _, _) = fixture(Vec::new()).await;
    two_servers_with_a_relay(&state, &[HOST_KEY, OTHER_KEY]).await;
    assert_eq!(goes_by(&state, "remote-a2", "remote-b").await, Ok(None));
    assert!(
        goes_by(&state, "remote-a", "remote-b")
            .await
            .unwrap()
            .is_some()
    );

    // The link over `remote-a2` reads another server, until its profile is
    // pointed at the first one under the link.
    let (_root, state, _, _) = fixture(Vec::new()).await;
    two_servers_with_a_relay(&state, &[HOST_KEY]).await;
    let mut elsewhere = two_servers_twice(&state, "remote-a");
    elsewhere[2]["transport"]["port"] = json!(2222);
    replace_catalog_profiles(&state.home, elsewhere);
    assert_eq!(goes_by(&state, "remote-a2", "remote-b").await, Err(()));

    // Removed and added again as it was: only the record says so.
    replace_catalog_profiles(&state.home, two_servers_twice(&state, "remote-a"));
    assert!(
        goes_by(&state, "remote-a2", "remote-b")
            .await
            .unwrap()
            .is_some()
    );
    record_removals(&state.home, &["remote-a2"]);
    assert_eq!(goes_by(&state, "remote-a2", "remote-b").await, Err(()));

    std::fs::write(state.home.join("backend-profiles.json"), b"{").unwrap();
    assert_eq!(goes_by(&state, "remote-a", "remote-b").await, Err(()));
}

/// A server and its copy share host keys, account and Dure home. Once either
/// was updated they are two backends to relay between.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_goes_between_a_server_and_its_copy() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    pin_two_servers_twice(&state);
    write_catalog_profiles(&state.home, two_servers_twice(&state, "the-copy"));
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-a2", Some(A2))).await.unwrap();
    give_relay(&state, "remote-a", "remote-a2", Some(A2))
        .await
        .unwrap();
    assert_eq!(
        goes_by(&state, "remote-a", "remote-a2").await,
        Ok(Some("remote-a>remote-a2".to_owned()))
    );
}

/// A relay goes out over the profile of B that the person gave it for, and
/// names the profile of A it was given for, though the sender names another of
/// B and the link reads A over another. Turned off between any two profiles of
/// the two backends, it is off.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_goes_over_the_profiles_it_was_given_for() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    // Both profiles of A have consent from before one was enough.
    pin_two_servers_twice(&state);
    write_catalog_profiles(&state.home, two_servers_twice(&state, "before"));
    for (profile, host) in [("remote-a", HOST), ("remote-a2", A2), ("remote-b2", GPU)] {
        give(&state, put(profile, Some(host))).await.unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    replace_catalog_profiles(&state.home, two_servers_twice(&state, "remote-a"));
    give_relay(&state, "remote-a2", "remote-b2", Some(GPU))
        .await
        .unwrap();
    let (state, log, inboxes) = reading(
        state,
        Remote::Relaying,
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered),
        FAST,
    );
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    wait_for_settlements(&log, ClientOutboxOutcomeV1::Delivered, 6).await;
    for (reached_by, request) in inboxes.given.lock().unwrap().iter() {
        assert_eq!(reached_by, "remote-b2");
        assert_eq!(request.from_profile_id, "remote-a2");
    }
    // Spent from the budget of the profile it was given for, whichever profile
    // the link reads: six of its 20 at once are gone, and none of the link's.
    let now = tokio::time::Instant::now();
    for (profile, left) in [("remote-a", true), ("remote-a2", false)] {
        let budgets = state.client_links.budgets(profile);
        let mut budgets = budgets.lock().unwrap();
        for _ in 0..15 {
            budgets.spend_relay("remote-b2", now);
        }
        assert_eq!(
            budgets.relay_ready_at("remote-b2", now) <= now,
            left,
            "{profile}"
        );
    }
    let off = withdraw_relay(&state, "remote-a", "remote-b").await;
    assert_eq!(off["removed"], true);
    assert!(relays(&state).await.is_empty());
    wait_for_settlements(&log, ClientOutboxOutcomeV1::NotDelivered, 14).await;
    assert_eq!(inboxes.given().len(), 6);
    keeper.abort();
}

/// How many of `remote-a`'s entries the link reported, as `outcome`.
fn settled_as(log: &Mutex<RemoteLog>, outcome: dure_app::ClientOutboxOutcomeV1) -> usize {
    log.lock()
        .unwrap()
        .settled
        .iter()
        .filter(|(_, settled)| *settled == outcome)
        .count()
}

/// Each relay can take the process-wide consent lock twice. Give a page
/// the workflow hang deadline, and fail immediately on an extra settlement.
async fn wait_for_settlements(
    log: &Mutex<RemoteLog>,
    outcome: dure_app::ClientOutboxOutcomeV1,
    expected: usize,
) {
    eventually(async || {
        let count = settled_as(log, outcome);
        assert!(
            count <= expected,
            "expected {expected} {outcome:?} settlements, got {count}"
        );
        count == expected
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "expected {expected} {outcome:?} settlements, got {}",
            settled_as(log, outcome)
        )
    });
}

// Exercise the waiting policy without spending three seconds of wall time.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test(start_paused = true)]
async fn a_slow_relay_settlement_ends_the_wait_as_soon_as_it_arrives() {
    use dure_app::ClientOutboxOutcomeV1::Unsupported;
    let log = Arc::new(Mutex::new(RemoteLog::default()));
    let remote = Arc::clone(&log);
    let start = tokio::time::Instant::now();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        remote
            .lock()
            .unwrap()
            .settled
            .extend((1..=20).map(|n| (carried(n), Unsupported)));
    });
    wait_for_settlements(&log, Unsupported, 20).await;
    assert_eq!(settled_as(&log, Unsupported), 20);
    assert!(start.elapsed() < Duration::from_millis(3_050));
}

/// A relay goes to the agent it names on B, over B's profile, with this
/// computer's name for A, its agent, the entry's digest and this computer as
/// B knows it; the relay's own budgets hold the rest back: 6 for one agent on
/// B, then one more for each the budget gives back.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_goes_to_the_agent_on_b_within_its_budgets() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    let (_root, state, log, inboxes) = relaying(
        Remote::Relaying,
        true,
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered),
        FAST,
    )
    .await;
    assert!(log.lock().unwrap().accepts.is_empty());
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    wait_for_settlements(&log, ClientOutboxOutcomeV1::Delivered, 6).await;
    held_entries_decided_again(&log, 20).await;
    assert_eq!(settled_as(&log, ClientOutboxOutcomeV1::Delivered), 6);
    assert!(log.lock().unwrap().accepts[0].contains(&"relay".to_owned()));
    let given = inboxes.given();
    assert_eq!(given.len(), 6);
    let first = &given[0];
    assert_eq!(inboxes.given.lock().unwrap()[0].0, "remote-b");
    assert_eq!(first.from_profile_id, "remote-a");
    assert_eq!(first.from_agent_id.as_str(), "agent-remote-1");
    assert_eq!(first.agent_id.as_str(), "agent-b-1");
    assert_eq!(first.text, "relay 1");
    assert_eq!(first.digest.len(), 32);
    assert_ne!(first.digest, given[1].digest);
    relay_budgets_refill().await;
    wait_for_settlements(&log, ClientOutboxOutcomeV1::Delivered, 7).await;
    held_entries_decided_again(&log, 20).await;
    assert_eq!(settled_as(&log, ClientOutboxOutcomeV1::Delivered), 7);
    let given = inboxes.given();
    assert_eq!(given.len(), 7);
    assert_eq!(given[6].text, "relay 7");
    keeper.abort();
}

/// Without the relay's own consent, beside both profiles', nothing is
/// relayed: each relay settles not delivered.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn nothing_is_relayed_without_the_relays_consent() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    let (_root, state, log, inboxes) = relaying(
        Remote::Relaying,
        false,
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered),
        FAST,
    )
    .await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    wait_for_settlements(&log, ClientOutboxOutcomeV1::NotDelivered, 20).await;
    assert!(inboxes.given().is_empty());
    keeper.abort();
}

/// A relay holds only while its two profiles expect two backends. Once B's
/// profile is repinned to A's generation, one backend under two host names
/// at a fixed TCP endpoint the two consents still hold for, the relay lists
/// as not holding, and every relay settles not delivered without reaching
/// B. No gate is left held: a withdrawal after them, which closes A's, B's
/// and the relay's gates, completes.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_settles_not_delivered_once_a_repin_makes_a_and_b_one_backend() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    let (_root, state, log, inboxes) = relaying(
        Remote::Relaying,
        true,
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered),
        FAST,
    )
    .await;
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );
    let mut repinned = remote_profile("remote-b", false);
    repinned["transport"]["host"] = json!(GPU);
    repinned["expected"]["generation"] = json!("generation-remote-a");
    replace_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            remote_profile("remote-a", false),
            repinned,
        ],
    );
    let listing = listed(&state).await;
    for consent in listing["consents"].as_array().unwrap() {
        assert_eq!(consent["holds"], true, "{consent}");
    }
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), false)]
    );
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    wait_for_settlements(&log, ClientOutboxOutcomeV1::NotDelivered, 20).await;
    assert!(inboxes.given().is_empty());
    // Check the gates themselves before waiting for the store change.
    let links = &state.client_links;
    for (name, gate) in [
        ("remote-a", links.gate("remote-a")),
        ("remote-b", links.gate("remote-b")),
        ("relay", links.relay_gate("remote-a", "remote-b")),
    ] {
        assert!(gate.try_write().is_ok(), "gate {name} is still held");
    }
    tokio::time::timeout(
        HANG_DEADLINE,
        withdraw_relay(&state, "remote-a", "remote-b"),
    )
    .await
    .expect("relay withdrawal did not finish after the repin");
    keeper.abort();
}

/// Withdrawing B's consent, or the relay's, while relays are held settles
/// them not delivered, and nothing more goes to B.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn withdrawing_one_side_mid_hold_settles_the_held_relays_not_delivered() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    for withdrawn in ["remote-b", "the relay"] {
        let (_root, state, log, inboxes) = relaying(
            Remote::Relaying,
            true,
            // B can't take them now: they are held.
            Relayed::Outcome(ClientLinkRelayOutcomeV1::Later),
            FAST,
        )
        .await;
        let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
        eventually(async || !inboxes.given().is_empty())
            .await
            .expect("B did not receive a relay attempt before withdrawal");
        holds_entries(&state, 20).await;
        if withdrawn == "remote-b" {
            link_request(
                &state,
                "client_link.consent.remove",
                json!({ "schemaVersion": 1, "profileId": "remote-b" }),
            )
            .await
            .unwrap();
        } else {
            withdraw_relay(&state, "remote-a", "remote-b").await;
        }
        let tried = inboxes.given().len();
        *inboxes.answer.lock().unwrap() = Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered);
        wait_for_settlements(&log, ClientOutboxOutcomeV1::NotDelivered, 20).await;
        assert_eq!(
            settled_as(&log, ClientOutboxOutcomeV1::Delivered),
            0,
            "{withdrawn}"
        );
        assert_eq!(inboxes.given().len(), tried, "{withdrawn}");
        keeper.abort();
    }
}

/// An older B, whose profile doesn't list relays, gets none: each settles
/// unsupported.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn an_older_b_settles_relays_unsupported() {
    use crate::client_link::Relayed;
    use dure_app::ClientOutboxOutcomeV1;
    let (_root, state, log, _) = relaying(Remote::Relaying, true, Relayed::Unsupported, FAST).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    wait_for_settlements(&log, ClientOutboxOutcomeV1::Unsupported, 20).await;
    keeper.abort();
}

/// Relays that wait only for the pace are never reported as not delivered,
/// however long they wait: the limit in age is for a B that can't take them.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn relays_that_wait_for_the_pace_are_not_let_go() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    let timing = crate::client_link::LinkTiming {
        relay_held_at_most: Duration::from_millis(50),
        ..FAST
    };
    let (_root, state, log, _) = relaying(
        Remote::Relaying,
        true,
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered),
        timing,
    )
    .await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    holds_entries(&state, 14).await;
    // A relay ages by the wall clock.
    tokio::time::sleep(timing.relay_held_at_most * 2).await;
    held_entries_decided_again(&log, 20).await;
    assert_eq!(settled_as(&log, ClientOutboxOutcomeV1::Delivered), 6);
    assert_eq!(log.lock().unwrap().settled.len(), 6);
    keeper.abort();
}

/// A relay is given up only when B, asked again, still can't take it: one
/// that B couldn't take once and then waited for the pace is not let go, and
/// each one B takes starts the time over.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_relay_b_could_not_take_once_is_not_let_go_for_the_pace() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    const LATER: Relayed = Relayed::Outcome(ClientLinkRelayOutcomeV1::Later);
    const TAKEN: Relayed = Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered);
    let timing = crate::client_link::LinkTiming {
        relay_held_at_most: Duration::from_secs(2),
        ..FAST
    };
    let (_root, state, log, inboxes) = relaying(Remote::Relaying, true, LATER, timing).await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || !inboxes.given().is_empty())
        .await
        .expect("B was not asked");
    *inboxes.answer.lock().unwrap() = TAKEN;
    wait_for_settlements(&log, ClientOutboxOutcomeV1::Delivered, 6).await;
    // The rest wait past the limit, for the pace alone. A relay ages by the
    // wall clock too.
    tokio::time::sleep(timing.relay_held_at_most).await;
    held_entries_decided_again(&log, 20).await;
    // B can't take the next at first, and then does.
    let asked = inboxes.given().len();
    *inboxes.answer.lock().unwrap() = LATER;
    relay_budgets_refill().await;
    eventually(async || inboxes.given().len() > asked)
        .await
        .expect("B was not asked again");
    *inboxes.answer.lock().unwrap() = TAKEN;
    clock_advances(timing.relay_held_at_most).await;
    wait_for_settlements(&log, ClientOutboxOutcomeV1::Delivered, 7).await;
    assert_eq!(settled_as(&log, ClientOutboxOutcomeV1::NotDelivered), 0);
    keeper.abort();
}

/// B refuses its link before A has anything to relay. A must not keep
/// trying the same login while B's link is parked.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_login_on_the_link_also_stops_relays() {
    use crate::client_link::Relayed;
    let (_root, state, log, inboxes) = relaying(
        Remote::Relaying,
        true,
        Relayed::Failed(LinkFailure::Unreachable),
        FAST,
    )
    .await;
    // Let B refuse the link before A can hand us its first page.
    log.lock().unwrap().deny_b = true;
    log.lock().unwrap().unreachable.push("remote-a".into());
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    eventually(async || phases(&state)[1] == Some(crate::client_link::LinkPhase::Parked))
        .await
        .expect("B did not refuse its link");
    log.lock().unwrap().unreachable.clear();
    state.client_links.consents_changed();
    held_entries_decided_again(&log, 20).await;
    clock_advances(Duration::from_secs(31)).await;
    held_entries_decided_again(&log, 20).await;
    assert!(inboxes.given().is_empty());
    keeper.abort();
}

/// The relay can be the first to learn that the server no longer accepts
/// the key. A read on the old connection does not prove a new login works.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_refused_login_on_a_relay_stops_other_relays_and_reconnects() {
    use crate::client_link::Relayed;
    let timing = crate::client_link::LinkTiming {
        sweep: crate::client_link::LinkTiming::STANDARD.sweep,
        ..FAST
    };
    let (_root, state, log, inboxes) = relaying(
        Remote::Relaying,
        true,
        Relayed::Failed(LinkFailure::LoginDenied),
        timing,
    )
    .await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    held_entries_decided_again(&log, 20).await;
    assert_eq!(inboxes.given().len(), 1);
    clock_advances(Duration::from_secs(31)).await;
    held_entries_decided_again(&log, 20).await;
    assert_eq!(inboxes.given().len(), 1);
    clock_advances(timing.sweep).await;
    held_entries_decided_again(&log, 20).await;
    assert_eq!(inboxes.given().len(), 2);
    log.lock().unwrap().disconnect_b = true;
    eventually(async || phases(&state)[1] == Some(crate::client_link::LinkPhase::Parked))
        .await
        .expect("B did not park when its old connection ended");
    clock_advances(timing.sweep).await;
    held_entries_decided_again(&log, 20).await;
    assert_eq!(inboxes.given().len(), 2);
    assert_eq!(
        log.lock()
            .unwrap()
            .opens
            .iter()
            .filter(|id| *id == "remote-b")
            .count(),
        1
    );

    log.lock().unwrap().disconnect_b = false;
    *inboxes.answer.lock().unwrap() =
        Relayed::Outcome(dure_app::ClientLinkRelayOutcomeV1::Delivered);
    clock_advances(timing.sweep).await;
    wait_for_settlements(&log, dure_app::ClientOutboxOutcomeV1::Delivered, 6).await;
    eventually(async || {
        state.client_links.state("remote-b").is_some_and(|link| {
            link.phase == crate::client_link::LinkPhase::Reading && link.failures_in_a_row == 0
        })
    })
    .await
    .expect("B did not recover after the login worked again");
    keeper.abort();
}

/// A relay B can't take is held only so long, from the read that handed it
/// out at the earliest, and then reported as not delivered.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn held_relays_are_bounded_in_age() {
    use crate::client_link::Relayed;
    use dure_app::{ClientLinkRelayOutcomeV1, ClientOutboxOutcomeV1};
    let timing = crate::client_link::LinkTiming {
        relay_held_at_most: Duration::from_millis(600),
        ..FAST
    };
    let (_root, state, log, _) = relaying(
        Remote::Relaying,
        true,
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Later),
        timing,
    )
    .await;
    let keeper = tokio::spawn(crate::client_link::keep_links(Arc::clone(&state)));
    wait_for_settlements(&log, ClientOutboxOutcomeV1::NotDelivered, 20).await;
    keeper.abort();

    let log = std::mem::take(&mut *log.lock().unwrap());
    assert_eq!(log.settled.len(), 20);
    let hold_ms = i64::try_from(timing.relay_held_at_most.as_millis()).unwrap();
    for (id, _) in &log.settled {
        let age_ms = log.relay_settled_ms[id] - log.relay_read_ms[id];
        assert!(age_ms >= hold_ms, "relay {id} settled after {age_ms} ms");
    }
}

/// A withdrawal keeps its gate closed until the store changed: no delivery
/// begins under it meanwhile, and none after.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_gate_stays_closed_while_its_change_runs() {
    let links = Arc::new(crate::client_link::Links::new(
        FAST,
        crate::client_link::Rates::STANDARD,
    ));
    let (done, finish) = tokio::sync::oneshot::channel::<()>();
    let closing = {
        let links = Arc::clone(&links);
        tokio::spawn(async move {
            links
                .close_gates_while(&["remote-b", "remote-a>remote-b"], async {
                    finish.await.unwrap();
                })
                .await;
        })
    };
    let gate = links.gate("remote-b");
    eventually(async || gate.try_read().is_err())
        .await
        .expect("the change did not close the gate for remote-b");
    assert!(links.relay_gate("remote-a", "remote-b").try_read().is_err());
    done.send(()).unwrap();
    closing.await.unwrap();
    assert_eq!(*gate.try_read().unwrap(), 1);
}

/// Profiles as real backends fill them: every backend names itself
/// `dure-local`, so that name never tells two apart. Two at different places,
/// each expecting its own generation, are two backends, and a relay between
/// them is given; one backend under two host names expects one generation,
/// and a relay between its two profiles is refused.
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn real_backends_are_told_apart_by_place_and_generation_not_by_name() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    ssh_references(&state);
    let real = |profile: &str, host: &str, generation: &str| {
        let mut real = remote_profile(profile, false);
        real["transport"]["host"] = json!(host);
        real["expected"]["backendId"] = json!("dure-local");
        real["expected"]["generation"] = json!(generation);
        real
    };
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            real("remote-a", HOST, "generation-1"),
            real("remote-b", GPU, "generation-2"),
        ],
    );
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    give(&state, put("remote-b", Some(GPU))).await.unwrap();
    give_relay(&state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), true)]
    );

    // remote-b turns out to be remote-a's backend under another host name.
    replace_catalog_profiles(
        &state.home,
        vec![
            local_profile(&crate::fixture_stream::endpoint(
                &state.home,
                "backend.sock",
            )),
            real("remote-a", HOST, "generation-1"),
            real("remote-b", GPU, "generation-1"),
        ],
    );
    withdraw_relay(&state, "remote-a", "remote-b").await;
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(GPU)).await),
        "client_link_relay_same_backend"
    );
}

/// The record's directory, made owner-only as the CLI makes it.
fn removals_directory(home: &Path) -> PathBuf {
    let path = home.join(dure_backend_client::profile_removals::PROFILE_REMOVALS_DIRECTORY);
    if !path.exists() {
        dure_private_files::create_private_directory(&path).unwrap();
    }
    path
}

/// `dure profiles remove` recording `profiles` as taken out now, as the CLI
/// writes them beside the catalog (#2202): one owner-only file each.
pub(super) fn record_removals(home: &Path, profiles: &[&str]) {
    let directory = removals_directory(home);
    let at = clock().unwrap();
    for profile in profiles {
        let removal = dure_backend_client::profile_removals::ProfileRemoval {
            profile_id: (*profile).to_owned(),
            removed_at_ms: at,
        };
        dure_backend_client::test_support::write_owner_file(
            &directory.join(removal.file_name()),
            &serde_json::to_vec(&removal).unwrap(),
            false,
        );
    }
}

/// An entry in the record's directory that isn't a removal: the record
/// can't be read.
fn spoil_removals(home: &Path) {
    dure_backend_client::test_support::write_owner_file(
        &removals_directory(home).join("remote-a-1.json"),
        b"{\"profileId\":",
        false,
    );
}

/// The removals still waiting in the record.
fn pending_removals(home: &Path) -> Vec<String> {
    dure_backend_client::profile_removals::profile_removals(home)
        .unwrap()
        .into_iter()
        .map(|removal| removal.profile_id)
        .collect()
}

/// What holds where a link or a relay looks: the profiles whose consent
/// holds, and whether the relay from `remote-a` to `remote-b` does.
async fn holding_now(state: &ServiceState) -> (Vec<String>, bool) {
    let mut profiles: Vec<String> = crate::client_link::holding_consents(state)
        .await
        .into_iter()
        .map(|consent| consent.profile_id)
        .collect();
    profiles.sort();
    let consents = rows(state).await;
    let link = consents
        .iter()
        .find(|consent| consent.profile_id == "remote-a");
    let relay = match link {
        Some(link) => crate::client_link::holding_relay(state, link, "remote-b").await,
        None => Ok(None),
    };
    (profiles, matches!(relay, Ok(Some(_))))
}

/// `remote-a` and `remote-b` with consent, and the relay from one to the
/// other.
async fn consents_and_relay(state: &ServiceState) {
    profiles_on_two_hosts(state);
    give(state, put("remote-a", Some(HOST))).await.unwrap();
    give(state, put("remote-b", Some(GPU))).await.unwrap();
    give_relay(state, "remote-a", "remote-b", Some(GPU))
        .await
        .unwrap();
    assert_eq!(
        holding_now(state).await,
        (vec!["remote-a".to_owned(), "remote-b".to_owned()], true)
    );
}

/// A profile removed while this backend runs drops its consent and every
/// relay to or from it, the way a withdrawal does: added again under the
/// same ID, pointing where it did and pinning what it did, before anything
/// read the consents meanwhile, it starts with none (#2202).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_profile_removed_and_added_again_as_it_was_starts_without_consent_or_relay() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    consents_and_relay(&state).await;
    let mut gpu = remote_profile("remote-b", false);
    gpu["transport"]["host"] = json!(GPU);
    let local = local_profile(&crate::fixture_stream::endpoint(
        &state.home,
        "backend.sock",
    ));
    record_removals(&state.home, &["remote-a"]);
    replace_catalog_profiles(&state.home, vec![local.clone(), gpu.clone()]);
    // Nothing holds for it from the moment it is recorded.
    assert_eq!(
        holding_now(&state).await,
        (vec!["remote-b".to_owned()], false)
    );
    // Added again as it was, with nothing read in between: only the
    // record says it went.
    replace_catalog_profiles(
        &state.home,
        vec![local, remote_profile("remote-a", false), gpu],
    );
    assert_eq!(
        holding_now(&state).await,
        (vec!["remote-b".to_owned()], false)
    );
    let list = listed(&state).await;
    assert_eq!(list["consents"].as_array().unwrap().len(), 1);
    assert_eq!(list["consents"][0]["consent"]["profileId"], "remote-b");
    assert_eq!(list["relays"], json!([]));
    assert_eq!(pending_removals(&state.home), Vec::<String>::new());
    assert!(!holds(&state, "remote-a").await);
    // A consent given again holds.
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert!(holds(&state, "remote-a").await);
}

/// Removals recorded while no consent is kept are taken out at the next
/// read, key or none: the record doesn't fill up for someone who never gave
/// one (#2202).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn removals_with_no_consent_kept_are_taken_out_at_the_next_read() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles_on_two_hosts(&state);
    record_removals(&state.home, &["remote-a", "remote-b"]);
    assert_eq!(listed(&state).await["consents"], json!([]));
    assert_eq!(pending_removals(&state.home), Vec::<String>::new());
}

/// A profile removed and added again as it was while this backend was down
/// finds its record waiting: its old consent and relays never hold again,
/// and a consent given after the record is handled holds (#2202).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_profile_removed_and_added_again_while_the_backend_was_down_starts_without_consent() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    consents_and_relay(&state).await;
    // The catalog this backend reads back is the one it had: only the
    // record says what happened meanwhile.
    record_removals(&state.home, &["remote-a"]);
    assert_eq!(
        holding_now(&state).await,
        (vec!["remote-b".to_owned()], false)
    );
    let list = listed(&state).await;
    let profiles: Vec<&Value> = list["consents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["consent"]["profileId"])
        .collect();
    assert_eq!(profiles, [&json!("remote-b")]);
    assert_eq!(list["relays"], json!([]));
    assert_eq!(pending_removals(&state.home), Vec::<String>::new());
    // Given again while another removal waits: that one is handled, this
    // one holds.
    record_removals(&state.home, &["remote-b"]);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(pending_removals(&state.home), Vec::<String>::new());
    assert_eq!(
        holding_now(&state).await,
        (vec!["remote-a".to_owned()], false)
    );
}

/// A record of removed profiles this backend can't read holds every consent
/// and relay back: none holds, each says why, and none is recorded until the
/// record is repaired. A withdrawal still goes, retiring the key as without
/// one, so a saved copy of its row never holds again (#2202).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn a_record_of_removals_that_cant_be_read_holds_every_consent_back() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    consents_and_relay(&state).await;
    spoil_removals(&state.home);
    assert_eq!(holding_now(&state).await, (Vec::new(), false));
    let list = listed(&state).await;
    for row in list["consents"].as_array().unwrap() {
        assert_eq!(row["holds"], false);
        assert_eq!(row["lapsed"], "removals_unreadable");
    }
    assert_eq!(list["consents"].as_array().unwrap().len(), 2);
    assert_eq!(
        relays(&state).await,
        [("remote-a>remote-b".to_owned(), false)]
    );
    assert_eq!(
        refused(give(&state, put("remote-a", Some(HOST))).await),
        "client_link_removals_unreadable"
    );
    assert_eq!(
        refused(give_relay(&state, "remote-a", "remote-b", Some(GPU)).await),
        "client_link_removals_unreadable"
    );
    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-b" }),
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["othersStopped"], true);
    assert_eq!(rows(&state).await.len(), 1);
}

/// The repair drops every consent and relay consent and empties the record,
/// so no consent from before holds, whatever the record named; one given
/// afterwards holds (#2202).
#[cfg(any(not(feature = "test-service"), feature = "test-workflow"))]
#[tokio::test]
async fn the_repair_drops_every_consent_and_empties_the_record() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    consents_and_relay(&state).await;
    spoil_removals(&state.home);
    let reset = link_request(
        &state,
        "client_link.consents.reset",
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(reset["removed"], true);
    assert_eq!(rows(&state).await, []);
    assert_eq!(state.store.client_link_relay_consents().await.unwrap(), []);
    assert_eq!(pending_removals(&state.home), Vec::<String>::new());
    assert_eq!(holding_now(&state).await, (Vec::new(), false));
    let list = listed(&state).await;
    assert_eq!(list["consents"], json!([]));
    assert_eq!(list["relays"], json!([]));
    // Nothing left to repair: it says so.
    let again = link_request(
        &state,
        "client_link.consents.reset",
        json!({ "schemaVersion": 1 }),
    )
    .await
    .unwrap();
    assert_eq!(again["removed"], false);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert!(holds(&state, "remote-a").await);
}
