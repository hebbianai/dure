//! Consent for a remote backend to reach this computer's agents (#1799,
//! slice 3a), over the backend wire. The system's prompt is a fake here:
//! no test shows the real one.
use std::sync::Mutex;
use std::time::Duration;

use dure_app::CLIENT_LINK_CAPABILITY_V1;
use dure_backend_client::test_support::{
    local_profile, remote_profile, replace_catalog, replace_catalog_profiles,
    write_catalog_profiles, write_ssh_reference_fixture,
};
use dure_presence::{Languages, PresenceError};

use super::*;
use crate::client_link::{AskPresence, ConsentAsking, PROMPT_WAIT};

fn shows(presence: &Arc<FakePresence>) -> ConsentAsking {
    ConsentAsking::presence(presence.clone())
}

/// The fixture's home holds the SSH profiles `remote-a` and `remote-b`
/// (pinned to `known-hosts-a` and `-b`) and the local one.
fn profiles(state: &ServiceState) -> std::collections::BTreeMap<String, PathBuf> {
    let paths = write_ssh_reference_fixture(&state.home);
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&state.home.join("backend.sock")),
            remote_profile("remote-a", false),
            remote_profile("remote-b", false),
        ],
    );
    paths
}

/// The system's prompt, answering `answer` and keeping what it was asked.
struct FakePresence {
    answer: Result<(), PresenceError>,
    asked: Mutex<Vec<(String, Duration)>>,
}

impl AskPresence for FakePresence {
    fn languages(&self) -> Languages {
        Languages::default()
    }

    fn ask(&self, words: &str, limit: Duration) -> Result<(), PresenceError> {
        self.asked.lock().unwrap().push((words.to_owned(), limit));
        self.answer
    }
}

fn prompt(answer: Result<(), PresenceError>) -> Arc<FakePresence> {
    Arc::new(FakePresence {
        answer,
        asked: Mutex::new(Vec::new()),
    })
}

async fn link_request(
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

fn put(profile: &str, typed_host: Option<&str>) -> Value {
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

async fn give(state: &ServiceState, body: Value) -> Result<Value, BackendDispatchError> {
    link_request(state, "client_link.consent.put", body).await
}

const HOST: &str = "build.example.test";
const WORDS: &str = "allow messages from agents on the server build.example.test (port 22, user dure_runner) to reach the agents this Mac introduced to that server";

/// Where no prompt can be shown, a terminal gives consent with the profile's
/// host typed. The consent keeps where the profile points and the host key
/// it pins, and holds until either changes; anyone may withdraw it.
#[tokio::test]
async fn a_terminal_gives_consent_that_holds_for_where_the_profile_points() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let paths = profiles(&state);
    let consent = give(&state, put("remote-a", Some(HOST))).await.unwrap();
    assert_eq!(
        consent["destination"],
        json!({ "host": HOST, "port": 22, "user": "dure_runner" })
    );
    assert_eq!(consent["grantedVia"], "terminal");
    assert_eq!(consent["hostKeyPin"].as_str().unwrap().len(), 64);
    let list = listed(&state).await;
    assert_eq!(list["asks"], "terminal");
    assert_eq!(list["consents"][0]["holds"], true);

    // The pinned host key changes: the consent no longer holds.
    std::fs::write(&paths["__KNOWN_HOSTS_A__"], b"another-host-key\n").unwrap();
    assert_eq!(listed(&state).await["consents"][0]["holds"], false);
    std::fs::write(&paths["__KNOWN_HOSTS_A__"], b"fixture-material\n").unwrap();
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
/// none, and for a profile that isn't remote or doesn't exist.
#[tokio::test]
async fn a_terminals_consent_that_cannot_be_what_it_says_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for (body, code) in [
        (
            put("remote-a", Some("other.example.test")),
            "client_link_consent_host_mismatch",
        ),
        (put("remote-a", None), "client_link_consent_host_mismatch"),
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

/// A profile that now points at another host, port or user has no consent,
/// even with the same host key pinned.
#[tokio::test]
async fn consent_holds_only_where_the_profile_pointed() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    for (field, value) in [
        ("host", json!("other.example.test")),
        ("port", json!(2222)),
        ("user", json!("someone_else")),
    ] {
        let mut moved = remote_profile("remote-a", false);
        moved["transport"][field] = value;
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

/// Where this account has the screen, the backend asks the person itself,
/// at the system's prompt, with fixed words naming the server from its own
/// catalog and the agents it opens up.
#[tokio::test]
async fn the_backend_asks_at_the_systems_prompt_with_fixed_words() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    let consent = give(&state, put("remote-a", None)).await.unwrap();
    assert_eq!(consent["grantedVia"], "presence");
    assert_eq!(
        *presence.asked.lock().unwrap(),
        vec![(WORDS.to_owned(), PROMPT_WAIT)]
    );
    let list = listed(&state).await;
    assert_eq!(list["asks"], "presence");
    assert_eq!(list["consents"][0]["holds"], true);

    // A wider scope reads differently.
    let mut any = put("remote-b", None);
    any["scope"] = json!("any");
    give(&state, any).await.unwrap();
    assert_eq!(
        presence.asked.lock().unwrap()[1].0,
        "allow messages from agents on the server build.example.test (port 22, user dure_runner) to reach any agent on this Mac"
    );

    // Consent given at the prompt holds for a backend that asks at a
    // terminal too.
    state.consent_asking = ConsentAsking::Terminal;
    assert_eq!(listed(&state).await["consents"][0]["holds"], true);
}

/// A prompt the person didn't pass gives no consent, and nothing falls back
/// to another way of asking.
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
        state.consent_asking = shows(&prompt(Err(answer)));
        assert_eq!(refused(give(&state, put("remote-a", None)).await), code);
    }
    assert_eq!(listed(&state).await["consents"], json!([]));
}

/// After a prompt the person declined or left, the backend shows no other
/// for a while, so that asking again and again can't wear them down. A
/// prompt that couldn't be shown, or one already open, starts no pause.
#[tokio::test]
async fn a_declined_prompt_pauses_the_next() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for answer in [PresenceError::Cancelled, PresenceError::Failed] {
        let presence = prompt(Err(answer));
        state.consent_asking = shows(&presence);
        give(&state, put("remote-a", None)).await.unwrap_err();
        assert_eq!(
            refused(give(&state, put("remote-b", None)).await),
            "client_link_consent_paused"
        );
        assert_eq!(presence.asked.lock().unwrap().len(), 1, "{answer:?}");
    }
    for answer in [PresenceError::Unavailable, PresenceError::Busy] {
        let presence = prompt(Err(answer));
        state.consent_asking = shows(&presence);
        give(&state, put("remote-a", None)).await.unwrap_err();
        give(&state, put("remote-a", None)).await.unwrap_err();
        assert_eq!(presence.asked.lock().unwrap().len(), 2, "{answer:?}");
    }
}

/// A backend that shows the prompt takes no typed host, and honours only
/// consent given at its prompt: a terminal's was given while nobody was at
/// the screen, where an agent can type the host itself.
#[tokio::test]
async fn a_backend_that_shows_the_prompt_honours_only_consent_given_there() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    assert_eq!(listed(&state).await["consents"][0]["holds"], false);
    assert_eq!(
        refused(give(&state, put("remote-b", Some(HOST))).await),
        "client_link_request_invalid"
    );
    assert!(presence.asked.lock().unwrap().is_empty());
    give(&state, put("remote-a", None)).await.unwrap();
    let list = listed(&state).await;
    assert_eq!(list["consents"][0]["consent"]["grantedVia"], "presence");
    assert_eq!(list["consents"][0]["holds"], true);
}

/// Consents of profiles the catalog no longer has are forgotten when
/// consent is next given, so they stay within the catalog's bound.
#[tokio::test]
async fn consent_for_a_removed_profile_is_forgotten() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for profile in ["remote-a", "remote-b"] {
        give(&state, put(profile, Some(HOST))).await.unwrap();
    }
    replace_catalog(&state.home, remote_profile("remote-a", false));
    assert_eq!(
        listed(&state).await["consents"].as_array().unwrap().len(),
        2
    );
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let list = listed(&state).await;
    assert_eq!(list["consents"].as_array().unwrap().len(), 1);
    assert_eq!(list["consents"][0]["consent"]["profileId"], "remote-a");
}
