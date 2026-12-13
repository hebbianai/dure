//! Consent for a remote backend to reach this computer's agents (#1799,
//! slice 3a), over the backend wire. The signature check itself, with real
//! processes on macOS, is `dure-caller-signature`'s.
use dure_backend_client::test_support::{
    local_profile, remote_profile, replace_catalog, write_catalog_profiles,
    write_ssh_reference_fixture,
};
use dure_caller_signature::OwnSigning;

use super::*;
use crate::client_link::CallerCheck;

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

async fn link_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
    caller: CallerCheck,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["client_link.v1".into()];
    wire.body = body;
    wire.caller = caller;
    dispatch(state, &wire).await
}

async fn consents(state: &ServiceState) -> Value {
    link_request(
        state,
        "client_link.consents",
        json!({ "schemaVersion": 1 }),
        CallerCheck::None,
    )
    .await
    .unwrap()["consents"]
        .clone()
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn terminal(profile: &str, typed_host: Option<&str>) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "profileId": profile,
        "scope": "introduced",
        "grantedVia": "terminal",
    });
    if let Some(host) = typed_host {
        body["typedHost"] = json!(host);
    }
    body
}

fn app(profile: &str, challenge: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "profileId": profile,
        "scope": "any",
        "grantedVia": "app",
        "challenge": challenge,
    })
}

const HOST: &str = "build.example.test";

/// Where no signed app can ask (this backend is no signed release), a
/// terminal gives consent with the profile's host typed. The consent keeps
/// where the profile points and the host key it pins, and holds until either
/// changes; anyone may withdraw it.
#[tokio::test]
async fn a_terminal_gives_consent_that_holds_for_where_the_profile_points() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let paths = profiles(&state);
    let consent = link_request(
        &state,
        "client_link.consent.put",
        terminal("remote-a", Some(HOST)),
        CallerCheck::None,
    )
    .await
    .unwrap();
    assert_eq!(
        consent["destination"],
        json!({ "host": HOST, "port": 22, "user": "dure_runner" })
    );
    assert_eq!(consent["grantedVia"], "terminal");
    assert_eq!(consent["hostKeyPin"].as_str().unwrap().len(), 64);
    assert_eq!(consents(&state).await[0]["holds"], true);

    // The pinned host key changes: the consent no longer holds.
    std::fs::write(&paths["__KNOWN_HOSTS_A__"], b"another-host-key\n").unwrap();
    assert_eq!(consents(&state).await[0]["holds"], false);

    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
        CallerCheck::None,
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(consents(&state).await, json!([]));
}

/// Consent is refused when it can't be what it says: a typed host that
/// isn't the profile's, the app's consent from a caller the connection
/// didn't find to be the signed app, a profile that isn't remote or doesn't
/// exist.
#[tokio::test]
async fn consent_that_cannot_be_what_it_says_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let challenge = "c".repeat(32);
    let attempt = |body, caller| link_request(&state, "client_link.consent.put", body, caller);
    for (body, code) in [
        (
            terminal("remote-a", Some("other.example.test")),
            "client_link_consent_host_mismatch",
        ),
        (
            app("remote-a", &challenge),
            "client_link_consent_not_the_app",
        ),
        (
            terminal("local", Some("localhost")),
            "client_link_profile_not_remote",
        ),
        (
            terminal("remote-z", Some(HOST)),
            "client_link_profile_unavailable",
        ),
        (terminal("remote-a", None), "client_link_request_invalid"),
    ] {
        assert_eq!(refused(attempt(body, CallerCheck::None).await), code);
    }
    // The app's consent, when the connection found the signed app, is taken.
    let consent = attempt(app("remote-a", &challenge), CallerCheck::ReleaseApp)
        .await
        .unwrap();
    assert_eq!(consent["grantedVia"], "app");
}

/// A signed release takes consent only from the app, and never honours a
/// terminal's consent, even one already in its store: another copy of the
/// backend, re-signed ad hoc, could have stored it.
#[tokio::test]
async fn a_release_backend_takes_and_honours_only_the_apps_consent() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    link_request(
        &state,
        "client_link.consent.put",
        terminal("remote-a", Some(HOST)),
        CallerCheck::None,
    )
    .await
    .unwrap();
    state.signing = OwnSigning::Release;
    assert_eq!(consents(&state).await[0]["holds"], false);
    assert_eq!(
        refused(
            link_request(
                &state,
                "client_link.consent.put",
                terminal("remote-b", Some(HOST)),
                CallerCheck::None,
            )
            .await
        ),
        "client_link_consent_needs_the_app"
    );
    link_request(
        &state,
        "client_link.consent.put",
        app("remote-a", &"c".repeat(32)),
        CallerCheck::ReleaseApp,
    )
    .await
    .unwrap();
    let listed = consents(&state).await;
    assert_eq!(listed[0]["consent"]["grantedVia"], "app");
    assert_eq!(listed[0]["holds"], true);
}

/// A backend that can't tell how its own code is signed takes no consent
/// and honours none.
#[tokio::test]
async fn a_backend_unsure_of_its_own_signature_takes_and_honours_no_consent() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    link_request(
        &state,
        "client_link.consent.put",
        terminal("remote-a", Some(HOST)),
        CallerCheck::None,
    )
    .await
    .unwrap();
    state.signing = OwnSigning::Unknown;
    assert_eq!(consents(&state).await[0]["holds"], false);
    for (body, caller) in [
        (terminal("remote-b", Some(HOST)), CallerCheck::None),
        (app("remote-b", &"c".repeat(32)), CallerCheck::ReleaseApp),
    ] {
        assert_eq!(
            refused(link_request(&state, "client_link.consent.put", body, caller).await),
            "client_link_consent_unavailable"
        );
    }
}

/// Consents of profiles the catalog no longer has are forgotten when
/// consent is next given, so they stay within the catalog's bound.
#[tokio::test]
async fn consent_for_a_removed_profile_is_forgotten() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    for profile in ["remote-a", "remote-b"] {
        link_request(
            &state,
            "client_link.consent.put",
            terminal(profile, Some(HOST)),
            CallerCheck::None,
        )
        .await
        .unwrap();
    }
    replace_catalog(&state.home, remote_profile("remote-a", false));
    assert_eq!(consents(&state).await.as_array().unwrap().len(), 2);
    link_request(
        &state,
        "client_link.consent.put",
        terminal("remote-a", Some(HOST)),
        CallerCheck::None,
    )
    .await
    .unwrap();
    let listed = consents(&state).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["consent"]["profileId"], "remote-a");
}

/// The handshake over a real connection: the challenge comes back on it,
/// and a put that answers it is checked against the process that sent both.
/// This test process is no signed app (and off macOS nothing is), so the
/// app's consent is refused; a challenge the connection never gave is too.
#[tokio::test]
async fn the_apps_consent_answers_a_challenge_on_the_same_connection() {
    let (_root, mut state, _, _) = fixture(Vec::new()).await;
    make_fixture_mutation_authority(&mut state);
    profiles(&state);
    let state = Arc::new(state);
    let (client, server) = UnixStream::pair().unwrap();
    let handled = tokio::spawn(handle_connection(Arc::clone(&state), server));
    let (reader, mut writer) = client.into_split();
    let mut reader = BufReader::new(reader);
    let request = |operation: &str, body: Value| {
        let mut source = serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_REQUEST_KIND,
            "requestId": format!("link-{}", operation.replace('.', "-")),
            "operation": operation,
            "expected": {
                "backendId": state.descriptor.backend_id,
                "generation": state.descriptor.generation,
                "protocol": {
                    "minimum": { "major": 1, "minor": 0 },
                    "maximum": { "major": 1, "minor": 0 }
                },
                "requiredCapabilities": ["client_link.v1", "backend.connection.persistent"]
            },
            "connection": { "mode": "persistent_v1" },
            "body": body
        }))
        .unwrap();
        source.push(b'\n');
        source
    };
    let mut answer = async |source: Vec<u8>| {
        writer.write_all(&source).await.unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    let challenged = answer(request(
        "client_link.consent.challenge",
        json!({ "schemaVersion": 1 }),
    ))
    .await;
    let challenge = challenged["result"]["challenge"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(challenge.len(), 32);
    let put = answer(request(
        "client_link.consent.put",
        app("remote-a", &challenge),
    ))
    .await;
    assert_eq!(put["error"]["code"], "client_link_consent_not_the_app");
    let unasked = answer(request(
        "client_link.consent.put",
        app("remote-a", &"c".repeat(32)),
    ))
    .await;
    assert_eq!(unasked["error"]["code"], "client_link_consent_not_the_app");
    drop(writer);
    handled.await.unwrap().unwrap();
    assert_eq!(consents(&state).await, json!([]));
}
