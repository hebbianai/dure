//! Consent for a remote backend to reach this computer's agents (#1799,
//! slice 3a), over the backend wire. The system's prompt is a fake here:
//! no test shows the real one, except one that runs only when asked to, on
//! a hosted macOS runner.
use std::sync::Mutex;
use std::time::Duration;

use dure_app::CLIENT_LINK_CAPABILITY_V1;
use dure_backend_client::test_support::{
    local_profile, remote_profile, replace_catalog, replace_catalog_profiles,
    write_catalog_profiles, write_ssh_reference_fixture,
};
use dure_presence::{Languages, PresenceError};

use super::*;
use crate::capability_wire::clock;
use crate::client_link::{AskPresence, ConsentAsking, PROMPT_WAIT};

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
    Arc::new(FakePresence {
        answer,
        delay: Duration::ZERO,
        asked: Mutex::new(Vec::new()),
    })
}

fn shows(presence: &Arc<FakePresence>) -> ConsentAsking {
    ConsentAsking::presence(presence.clone())
}

fn asked(presence: &FakePresence) -> usize {
    presence.asked.lock().unwrap().len()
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

/// A request a terminal sends: the host the person typed, if any.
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

/// A request the CLI sends where the backend shows the prompt: the code it
/// showed the person.
fn coded(profile: &str) -> Value {
    let mut body = put(profile, None);
    body["code"] = json!("4821");
    body
}

async fn give(state: &ServiceState, body: Value) -> Result<Value, BackendDispatchError> {
    link_request(state, "client_link.consent.put", body).await
}

const HOST: &str = "build.example.test";
const WORDS: &str = "allow messages from agents on the server build.example.test (port 22, user dure_runner) to reach the agents this Mac introduced to that server (code 4821)";

/// On Linux and Windows a terminal gives consent with the profile's host
/// typed. The consent keeps where the profile points and the host key it
/// pins, and holds until either changes; anyone may withdraw it.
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
/// none, with a prompt's code, and for a profile that isn't remote or
/// doesn't exist.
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

/// How this backend asks is the platform's, whoever is at the screen and
/// however it was started: a Mac always asks at the prompt, takes no typed
/// host and honours no terminal's consent.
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
/// opens up and the asking command's code.
#[tokio::test]
async fn the_backend_asks_at_the_systems_prompt_with_fixed_words() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    let consent = give(&state, coded("remote-a")).await.unwrap();
    assert_eq!(consent["grantedVia"], "presence");
    assert_eq!(
        *presence.asked.lock().unwrap(),
        vec![(WORDS.to_owned(), PROMPT_WAIT)]
    );
    let list = listed(&state).await;
    assert_eq!(list["asks"], "presence");
    assert_eq!(list["consents"][0]["holds"], true);

    // A wider scope reads differently.
    let mut any = coded("remote-b");
    any["scope"] = json!("any");
    any["code"] = json!("0377");
    give(&state, any).await.unwrap();
    assert_eq!(
        presence.asked.lock().unwrap()[1].0,
        "allow messages from agents on the server build.example.test (port 22, user dure_runner) to reach any agent on this Mac (code 0377)"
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
        state
            .store
            .clear_client_link_prompt_refusals()
            .await
            .unwrap();
        state.consent_asking = shows(&prompt(Err(answer)));
        assert_eq!(refused(give(&state, coded("remote-a")).await), code);
    }
    assert_eq!(listed(&state).await["consents"], json!([]));
}

/// After a prompt the person declined or left, no other is shown for a
/// while, also by a backend started again: the store keeps the refusals.
/// Each refusal in a row doubles the pause, and passing a prompt ends the
/// run. A prompt that couldn't be shown, or one already open, counts for
/// nothing.
#[tokio::test]
async fn a_refused_prompt_pauses_the_next_longer_each_time() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let declined = prompt(Err(PresenceError::Cancelled));
    state.consent_asking = shows(&declined);
    give(&state, coded("remote-a")).await.unwrap_err();
    // A backend started again shows no prompt either.
    let again = prompt(Ok(()));
    state.consent_asking = shows(&again);
    assert_eq!(
        refused(give(&state, coded("remote-b")).await),
        "client_link_consent_paused"
    );
    assert_eq!(asked(&again), 0);

    // 31 s after one refusal the prompt shows again; refused once more, it
    // pauses for a minute.
    let now = clock().unwrap();
    state
        .store
        .clear_client_link_prompt_refusals()
        .await
        .unwrap();
    state
        .store
        .record_client_link_prompt_refusal(now - 31_000)
        .await
        .unwrap();
    let failed = prompt(Err(PresenceError::Failed));
    state.consent_asking = shows(&failed);
    give(&state, coded("remote-a")).await.unwrap_err();
    assert_eq!(asked(&failed), 1);
    let refusals = state
        .store
        .client_link_prompt_refusals()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(refusals.in_a_row, 2);
    assert_eq!(
        refusals.paused_until_ms() - refusals.last_at_ms,
        2 * dure_app::CLIENT_LINK_FIRST_PAUSE_MS
    );

    // Once the pause is over, passing a prompt gives consent and ends the
    // run of refusals.
    state
        .store
        .clear_client_link_prompt_refusals()
        .await
        .unwrap();
    state
        .store
        .record_client_link_prompt_refusal(now - 31_000)
        .await
        .unwrap();
    state.consent_asking = shows(&again);
    give(&state, coded("remote-a")).await.unwrap();
    assert_eq!(
        state.store.client_link_prompt_refusals().await.unwrap(),
        None
    );

    for answer in [PresenceError::Unavailable, PresenceError::Busy] {
        let presence = prompt(Err(answer));
        state.consent_asking = shows(&presence);
        give(&state, coded("remote-a")).await.unwrap_err();
        give(&state, coded("remote-a")).await.unwrap_err();
        assert_eq!(asked(&presence), 2, "{answer:?}");
    }
}

/// One question is open at a time: a second request while the prompt is
/// open is told so, and shows nothing.
#[tokio::test]
async fn a_second_request_while_the_prompt_is_open_is_busy() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let slow = Arc::new(FakePresence {
        answer: Ok(()),
        delay: Duration::from_millis(300),
        asked: Mutex::new(Vec::new()),
    });
    state.consent_asking = shows(&slow);
    let (first, second) = tokio::join!(give(&state, coded("remote-a")), async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        give(&state, coded("remote-b")).await
    });
    first.unwrap();
    assert_eq!(refused(second), "client_link_consent_busy");
    assert_eq!(asked(&slow), 1);
}

/// A backend that shows the prompt takes no typed host, nor a request
/// without the asking command's code, and honours only consent given at
/// its prompt: a terminal's can have come from an agent that sent the host
/// itself.
#[tokio::test]
async fn a_backend_that_shows_the_prompt_honours_only_consent_given_there() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    give(&state, put("remote-a", Some(HOST))).await.unwrap();
    let presence = prompt(Ok(()));
    state.consent_asking = shows(&presence);
    assert_eq!(listed(&state).await["consents"][0]["holds"], false);
    for body in [put("remote-b", Some(HOST)), put("remote-b", None)] {
        assert_eq!(
            refused(give(&state, body).await),
            "client_link_request_invalid"
        );
    }
    assert_eq!(asked(&presence), 0);
    give(&state, coded("remote-a")).await.unwrap();
    let list = listed(&state).await;
    assert_eq!(list["consents"][0]["consent"]["grantedVia"], "presence");
    assert_eq!(list["consents"][0]["holds"], true);
}

/// Consents of profiles the catalog no longer has are forgotten whenever
/// consents are read, so a profile added again under the same ID starts
/// without one.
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
    replace_catalog_profiles(
        &state.home,
        vec![
            remote_profile("remote-a", false),
            remote_profile("remote-b", false),
        ],
    );
    assert_eq!(
        listed(&state).await["consents"].as_array().unwrap().len(),
        1
    );
}

/// The real prompt, for a hosted macOS runner with its account logged in at
/// the screen, where the probe workflow takes a screenshot of it: never
/// where a person works. It runs only with `DURE_SHOW_THE_REAL_PROMPT=1`
/// and `--ignored`. Nobody answers, so after the wait the prompt closes as
/// declined, and the next request is paused without a prompt.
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
    let mut any = coded("remote-a");
    any["scope"] = json!("any");
    let started = std::time::Instant::now();
    assert_eq!(
        refused(give(&state, any.clone()).await),
        "client_link_consent_declined"
    );
    assert!(started.elapsed() >= PROMPT_WAIT);
    assert_eq!(
        refused(give(&state, any).await),
        "client_link_consent_paused"
    );
}
