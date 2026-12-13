//! Consent for a remote backend to reach this computer's agents (#1799,
//! slice 3a), over the backend wire.
use dure_backend_client::test_support::{
    local_profile, remote_profile, write_catalog_profiles, write_ssh_reference_fixture,
};

use super::*;
use crate::caller_signature::CallerSignature;

/// The fixture's home holds one SSH profile (`remote-a`, pinned to
/// `known-hosts-a`) and the local one.
fn profiles(state: &ServiceState) -> std::collections::BTreeMap<String, PathBuf> {
    let paths = write_ssh_reference_fixture(&state.home);
    write_catalog_profiles(
        &state.home,
        vec![
            local_profile(&state.home.join("backend.sock")),
            remote_profile("remote-a", false),
        ],
    );
    paths
}

async fn link_request(
    state: &ServiceState,
    operation: &str,
    body: Value,
    caller: CallerSignature,
) -> Result<Value, BackendDispatchError> {
    let mut wire = orchestration_backend_request(state, operation, "", Value::Null);
    wire.operation = operation.into();
    wire.expected.required_capabilities = vec!["client_link.v1".into()];
    wire.body = body;
    wire.caller = caller;
    dispatch(state, &wire).await
}

fn refused(result: Result<Value, BackendDispatchError>) -> String {
    backend_error_body(result.unwrap_err())["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn put(profile: &str, via: &str, typed_host: Option<&str>) -> Value {
    let mut body = json!({
        "schemaVersion": 1,
        "profileId": profile,
        "scope": "introduced",
        "grantedVia": via,
    });
    if let Some(host) = typed_host {
        body["typedHost"] = json!(host);
    }
    body
}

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
        put("remote-a", "terminal", Some("build.example.test")),
        CallerSignature::Unverified,
    )
    .await
    .unwrap();
    assert_eq!(
        consent["destination"],
        json!({ "host": "build.example.test", "port": 22, "user": "dure_runner" })
    );
    assert_eq!(consent["grantedVia"], "terminal");
    assert_eq!(consent["hostKeyPin"].as_str().unwrap().len(), 64);
    let list = |state| async move {
        link_request(
            state,
            "client_link.consents",
            json!({ "schemaVersion": 1 }),
            CallerSignature::Unverified,
        )
        .await
        .unwrap()
    };
    assert_eq!(list(&state).await["consents"][0]["holds"], true);

    // The pinned host key changes: the consent no longer holds.
    let known_hosts = &paths["__KNOWN_HOSTS_A__"];
    std::fs::write(known_hosts, b"another-host-key\n").unwrap();
    assert_eq!(list(&state).await["consents"][0]["holds"], false);

    let removed = link_request(
        &state,
        "client_link.consent.remove",
        json!({ "schemaVersion": 1, "profileId": "remote-a" }),
        CallerSignature::Unverified,
    )
    .await
    .unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(list(&state).await["consents"], json!([]));
}

/// Consent is refused when it can't be what it says: a typed host that
/// isn't the profile's, the app's consent from a process that isn't the
/// signed app, a profile that isn't remote or doesn't exist.
#[tokio::test]
async fn consent_that_cannot_be_what_it_says_is_refused() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    profiles(&state);
    let attempt = |body, caller| link_request(&state, "client_link.consent.put", body, caller);
    assert_eq!(
        refused(
            attempt(
                put("remote-a", "terminal", Some("other.example.test")),
                CallerSignature::Unverified
            )
            .await
        ),
        "client_link_consent_host_mismatch"
    );
    assert_eq!(
        refused(attempt(put("remote-a", "app", None), CallerSignature::Unverified).await),
        "client_link_consent_not_the_app"
    );
    assert_eq!(
        refused(
            attempt(
                put("local", "terminal", Some("localhost")),
                CallerSignature::Unverified
            )
            .await
        ),
        "client_link_profile_not_remote"
    );
    assert_eq!(
        refused(
            attempt(
                put("remote-z", "terminal", Some("x")),
                CallerSignature::Unverified
            )
            .await
        ),
        "client_link_profile_unavailable"
    );
    assert_eq!(
        refused(
            attempt(
                put("remote-a", "terminal", None),
                CallerSignature::Unverified
            )
            .await
        ),
        "client_link_request_invalid"
    );
    // The app's consent from the signed app is taken.
    let consent = attempt(put("remote-a", "app", None), CallerSignature::ReleaseApp)
        .await
        .unwrap();
    assert_eq!(consent["grantedVia"], "app");
}
