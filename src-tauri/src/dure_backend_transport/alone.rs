//! What the backend serves one request a connection
//! ([`served_alone`](dure_backend_client::served_alone)): the
//! value a person gives an agent's command (#2843). It goes to this
//! computer's backend on a connection of its own, which asks for no
//! persistence, and the backend closes that connection once it has answered.
//! The connections the other requests share are left as they are.
//!
//! What the backend keeps for the person
//! ([`kept_for_the_person`](dure_backend_client::kept_for_the_person)) goes
//! the same way to one that has the app answer first.

use std::path::Path;

use dure_backend_client::peer::BackendProgram;
use dure_backend_client::{
    exchange_alone, exchange_answering, kept_for_the_person, parse_response, selected_profile,
    serialize_request_alone, DureBackendRouteV1, DureBackendTransportError,
    DureBackendTransportResult, SelectedProfile, APP_ANSWERS_CAPABILITY, PERSISTENT_CAPABILITY,
};
use serde_json::Value;
use tokio::time::Instant;

use super::{DureBackendTransportState, SupportedOperation};

/// The app selects the program independently of the profile and socket.
pub(crate) fn backend_program() -> Option<BackendProgram> {
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    return BackendProgram::this_build();
    #[cfg(all(not(test), target_os = "macos"))]
    return Some(BackendProgram::Release);
    #[cfg(all(not(test), target_os = "linux"))]
    {
        let channel = crate::app_channel::current_name().ok()?;
        let companion =
            crate::dure_cli_install::installed_companion(&channel, &dirs::home_dir()?).ok()?;
        BackendProgram::installed(companion)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

/// Whether `selected` is this computer's backend and has the app answer
/// before it serves `operation`. An older one doesn't, and gets the request on
/// the connection the others share.
pub(super) fn app_answers(selected: &SelectedProfile, operation: &str) -> bool {
    let declared = &selected.profile.expected.capabilities;
    kept_for_the_person(operation).is_some()
        && selected.profile.transport.local_address().is_some()
        && declared.iter().any(|name| name == APP_ANSWERS_CAPABILITY)
}

impl DureBackendTransportState {
    /// `operation` on a connection of its own to `selected`, this computer's
    /// backend, answered as the shared connections answer.
    pub(super) async fn request_alone(
        &self,
        root: &Path,
        route: &DureBackendRouteV1,
        selected: &SelectedProfile,
        operation: SupportedOperation<'_>,
        body: &Value,
        id: &str,
    ) -> Result<DureBackendTransportResult, DureBackendTransportError> {
        let mut required = operation.required(selected, body)?;
        required.retain(|capability| *capability != PERSISTENT_CAPABILITY);
        let answering = app_answers(selected, operation.name);
        if answering {
            required.push(APP_ANSWERS_CAPABILITY);
        }
        let request = serialize_request_alone(selected, id, operation.name, body, &required)?;
        let deadline = Instant::now() + selected.profile.deadline();
        let answer = if answering {
            exchange_answering(selected, id, &request.0, deadline).await?
        } else {
            let program =
                backend_program().ok_or_else(DureBackendTransportError::untrusted_peer)?;
            exchange_alone(&program, selected, &request.0, deadline).await?
        };
        let answered = parse_response(&answer, id, selected, &required)?;
        let current = selected_profile(root, &self.config, route.profile_id())?;
        if !current.same_connection_identity(selected) {
            return Err(DureBackendTransportError::new(
                "backend_transport_generation_changed",
                "the selected backend changed while the request was in flight",
            ));
        }
        Ok(answered)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use dure_backend_client::test_support::{local_profile, write_catalog};
    use dure_backend_client::{
        now_ms, RuntimeConfig, APP_ANSWERS_CAPABILITY, BACKEND_PROTOCOL_API, BACKEND_RESPONSE_KIND,
        PERSISTENT_CAPABILITY,
    };
    use serde_json::{json, Value};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    use super::super::DureBackendTransportState;

    const SECRET: &str = "team.personal_secret";
    const SECRET_CAPABILITY: &str = "team.personal_secret.v1";
    const READ: &str = "client_view.authority.read";

    const REMOVE: &str = "storage.conversations.remove";
    const REMOVE_CAPABILITY: &str = "storage.conversations.remove.v1";

    fn answer(request: &Value, result: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": BACKEND_RESPONSE_KIND,
            "requestId": request["requestId"],
            "backend": {
                "id": "dure-local",
                "generation": "local-v1-11111111111111111111111111111111",
                "protocol": { "major": 1, "minor": 0 },
                "capabilities": [
                    PERSISTENT_CAPABILITY, READ, SECRET_CAPABILITY, REMOVE_CAPABILITY,
                    APP_ANSWERS_CAPABILITY
                ],
                "observedAtMs": now_ms().unwrap()
            },
            "result": result
        }))
        .unwrap()
    }

    async fn read_request(stream: &mut BufReader<tokio::net::UnixStream>) -> Value {
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// The person's give goes to this computer's backend on a connection of
    /// its own, which asks for no persistence, and the backend's answer is
    /// read to that connection's end, as the backend serves it alone (#2843).
    /// The request before it and the one after share their connection still.
    #[tokio::test]
    async fn a_secret_goes_on_a_connection_of_its_own_and_the_rest_keep_theirs() {
        let temporary = tempfile::Builder::new()
            .prefix("dure-alone-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let mut profile = local_profile(&socket_path);
        profile["expected"]["capabilities"] =
            json!([PERSISTENT_CAPABILITY, READ, SECRET_CAPABILITY]);
        write_catalog(root, profile);
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let current =
            super::selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap();
        let (recovery, mut requests) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                current.profile.clone(),
            );
        let coordinator = recovery.clone();
        let server = tokio::spawn(async move {
            let (shared, _) = listener.accept().await.unwrap();
            let mut shared = BufReader::new(shared);
            let first = read_request(&mut shared).await;
            assert_eq!(first["connection"]["mode"], "persistent_v1");
            let mut framed = answer(&first, json!({ "schemaVersion": 1, "authority": null }));
            framed.push(b'\n');
            shared.get_mut().write_all(&framed).await.unwrap();

            // The first connection ends before its reply. Recovery must
            // repeat that request with its original identity.
            let (lost, _) = listener.accept().await.unwrap();
            let original = read_request(&mut BufReader::new(lost)).await;
            let recovery = requests.recv().await.unwrap();
            coordinator.complete_for_test(&recovery.ticket, current.profile);
            let (own, _) = listener.accept().await.unwrap();
            let mut own = BufReader::new(own);
            let given = read_request(&mut own).await;
            assert_eq!(given["operation"], SECRET);
            assert_eq!(given["requestId"], original["requestId"]);
            assert_eq!(given.get("connection"), None, "{given}");
            assert_eq!(
                given["expected"]["requiredCapabilities"],
                json!([SECRET_CAPABILITY]),
                "{given}"
            );
            // Unframed, and then closed: as the backend answers one request.
            let held = json!({ "schemaVersion": 1, "cards": [] });
            own.get_mut()
                .write_all(&answer(&given, held))
                .await
                .unwrap();
            own.get_mut().shutdown().await.unwrap();

            let last = read_request(&mut shared).await;
            assert_eq!(last["operation"], READ);
            let mut framed = answer(&last, json!({ "schemaVersion": 1, "authority": null }));
            framed.push(b'\n');
            shared.get_mut().write_all(&framed).await.unwrap();
        });
        let state = DureBackendTransportState {
            recovery,
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let route = dure_backend_client::DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };
        let read = || {
            json!({
                "schemaVersion": 1,
                "namespace": { "tenantId": "tenant", "userId": "user", "clientId": "client" }
            })
        };
        let first = state.request(root, &route, READ, read(), None).await;
        let held = json!({ "schemaVersion": 1, "held": { "conversation": "cnv-1" } });
        let given = state.request(root, &route, SECRET, held, None).await;
        let last = state.request(root, &route, READ, read(), None).await;

        assert_eq!(first.unwrap().backend_id, "dure-local");
        assert_eq!(given.unwrap().result["cards"], json!([]));
        assert_eq!(last.unwrap().backend_id, "dure-local");
        tokio::time::timeout(Duration::from_secs(1), server)
            .await
            .expect("each request must reach the fixture backend")
            .unwrap();
        state.close().await;
    }

    /// A request kept for the person, to a backend that offers `capabilities`
    /// and is played by `backend`.
    async fn removes<F: std::future::Future<Output = ()> + Send + 'static>(
        capabilities: &[&str],
        backend: impl FnOnce(BufReader<tokio::net::UnixStream>) -> F,
    ) {
        let temporary = tempfile::Builder::new()
            .prefix("dure-answers-")
            .tempdir_in("/tmp")
            .unwrap();
        let root = temporary.path();
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = root.join("backend.sock");
        let mut profile = local_profile(&socket_path);
        profile["expected"]["capabilities"] = json!(capabilities);
        write_catalog(root, profile);
        let listener = tokio::net::UnixListener::bind(&socket_path).unwrap();
        let current =
            super::selected_profile(root, &RuntimeConfig::default(), Some("local")).unwrap();
        let (recovery, _requests) =
            crate::dure_backend_coordinator::ManagedBackendCoordinatorHandle::ready_for_test(
                current.profile,
            );
        let state = DureBackendTransportState {
            recovery,
            config: RuntimeConfig {
                profile_selector_override: Some("local".into()),
                ..RuntimeConfig::default()
            },
            ..DureBackendTransportState::default()
        };
        let route = dure_backend_client::DureBackendRouteV1::Selected {
            profile_id: Some("local".into()),
        };
        let body = json!({ "schemaVersion": 1 });
        let request = state.request(root, &route, REMOVE, body, None);
        let served = async {
            let (stream, _) = listener.accept().await.unwrap();
            backend(BufReader::new(stream)).await;
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(request, served)
        })
        .await
        .expect("the request must reach the fixture backend");
        assert_eq!(result.unwrap().result["removed"], 1);
        state.close().await;
    }

    #[tokio::test]
    async fn the_app_answers_for_its_own_request_on_the_connection_it_sent_it_over() {
        let offered = [
            PERSISTENT_CAPABILITY,
            REMOVE_CAPABILITY,
            APP_ANSWERS_CAPABILITY,
        ];
        removes(&offered, |mut stream| async move {
            let request = read_request(&mut stream).await;
            assert_eq!(request["operation"], REMOVE);
            assert_eq!(request.get("connection"), None, "{request}");
            assert_eq!(
                request["expected"]["requiredCapabilities"],
                json!([REMOVE_CAPABILITY, APP_ANSWERS_CAPABILITY]),
                "{request}"
            );
            let asked = json!({
                "schemaVersion": 1,
                "kind": "dure.backend.app_check",
                "requestId": request["requestId"],
                "value": "a value of this request"
            });
            let line = format!("{asked}\n");
            stream.get_mut().write_all(line.as_bytes()).await.unwrap();
            let mut expected = asked;
            expected["kind"] = json!("dure.backend.app_answer");
            assert_eq!(read_request(&mut stream).await, expected);
            // It says nothing more, and stays.
            let mut more = String::new();
            let more = stream.read_line(&mut more);
            assert!(tokio::time::timeout(Duration::from_millis(100), more)
                .await
                .is_err());
            let reply = answer(&request, json!({ "removed": 1 }));
            stream.get_mut().write_all(&reply).await.unwrap();
        })
        .await;
    }

    #[tokio::test]
    async fn a_backend_that_does_not_ask_gets_the_request_as_before() {
        let offered = [PERSISTENT_CAPABILITY, REMOVE_CAPABILITY];
        removes(&offered, |mut stream| async move {
            let request = read_request(&mut stream).await;
            assert_eq!(request["connection"]["mode"], "persistent_v1");
            let required = request["expected"]["requiredCapabilities"]
                .as_array()
                .unwrap();
            assert!(required.contains(&json!(REMOVE_CAPABILITY)), "{request}");
            assert!(
                !required.contains(&json!(APP_ANSWERS_CAPABILITY)),
                "{request}"
            );
            let mut framed = answer(&request, json!({ "removed": 1 }));
            framed.push(b'\n');
            stream.get_mut().write_all(&framed).await.unwrap();
            let mut end = String::new();
            stream.read_line(&mut end).await.unwrap();
        })
        .await;
    }
}
