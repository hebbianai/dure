//! The backend transport's wire: a request line, and the response or error
//! that answers it, checked against the selected profile.
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app_protocol::{
    AGENT_PERSON_INPUT_CAPABILITY_V1, AgentInputOriginV1, MAX_ACCEPTED_BACKEND_CAPABILITIES_V1,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::WipedBytes;
use crate::{
    DureBackendRouteAuthorityV1, DureBackendTransportError, ProtocolVersion, SelectedProfile,
    compare_version, route_authority, valid_capability, valid_token,
};

pub const BACKEND_PROTOCOL_API: &str = "dure.backend-transport/v1";
pub const BACKEND_REQUEST_KIND: &str = "dure.backend.request";
pub const BACKEND_RESPONSE_KIND: &str = "dure.backend.response";
pub const BACKEND_ERROR_KIND: &str = "dure.backend.error";
pub const PERSISTENT_CAPABILITY: &str = "backend.connection.persistent";

/// What a backend serves one request a connection, closing the connection
/// once it has answered: the value a person gives an agent's command
/// (`team.personal_secret`, #2843). Its request asks for no persistence
/// ([`serialize_request_alone`]) and goes on a connection of its own
/// ([`exchange_alone`](crate::exchange_alone)).
pub const SERVED_ALONE: [&str; 1] = ["team.personal_secret"];

pub fn served_alone(operation: &str) -> bool {
    SERVED_ALONE.contains(&operation)
}

/// A backend that names this serves what it keeps for the person once the app
/// has answered on the connection its request came over
/// ([`exchange_answering`](crate::exchange_answering)).
pub const APP_ANSWERS_CAPABILITY: &str = "backend.app_answers.v1";
pub const RESUME_CHOICE_CAPABILITY: &str = "agent_runtime.resume_choice.v1";

/// What a backend serves to the person's own app alone, by the capability the
/// request needs. The backend and the app both ask here, so an operation added
/// to this list is asked about and answered like the others.
pub fn kept_for_the_person(operation: &str) -> Option<&'static str> {
    match operation {
        "storage.conversations.remove" => Some("storage.conversations.remove.v1"),
        "agent_runtime.resume_choice.set" | "agent_runtime.resume_choice.answer" => {
            Some(RESUME_CHOICE_CAPABILITY)
        }
        "agent_runtime.pr_review.person_answer.v1" => {
            Some("agent_runtime.pr_review.person_answer.v1")
        }
        _ => None,
    }
}

/// The longest line either side takes for an [`AppCheckV1`].
pub const MAX_APP_CHECK_BYTES: usize = 4096;

/// The line a backend sends before it serves such a request, and the app's
/// answer to it: the same value, for the same request.
#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppCheckV1 {
    schema_version: u16,
    kind: AppCheckKind,
    request_id: String,
    value: String,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
enum AppCheckKind {
    #[serde(rename = "dure.backend.app_check")]
    Asked,
    #[serde(rename = "dure.backend.app_answer")]
    Answered,
}

impl AppCheckV1 {
    /// A question about `request_id` with a value of its own. None where the
    /// system gives no random bytes.
    pub fn ask(request_id: &str) -> Option<Self> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).ok()?;
        Some(Self {
            schema_version: 1,
            kind: AppCheckKind::Asked,
            request_id: request_id.into(),
            value: hex(&bytes),
        })
    }

    /// The question about `request_id` in `line`, if it is one.
    pub fn asked_about(request_id: &str, line: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(line).ok().filter(|asked| {
            asked.schema_version == 1
                && asked.kind == AppCheckKind::Asked
                && asked.request_id == request_id
        })
    }

    #[must_use]
    pub fn answer(self) -> Self {
        Self {
            kind: AppCheckKind::Answered,
            ..self
        }
    }

    pub fn line(&self) -> Option<Vec<u8>> {
        let mut line = serde_json::to_vec(self).ok()?;
        line.push(b'\n');
        (line.len() <= MAX_APP_CHECK_BYTES).then_some(line)
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut output, byte| {
        let _ = write!(output, "{byte:02x}");
        output
    })
}

pub const MAX_CLOCK_SKEW_MS: i64 = 60_000;
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DureBackendTransportResult {
    pub schema_version: u16,
    pub backend_id: String,
    pub backend_generation: String,
    pub command_approval: bool,
    pub route_authority: DureBackendRouteAuthorityV1,
    pub result: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireResponse {
    pub schema_version: u16,
    pub api_version: String,
    pub kind: String,
    pub request_id: String,
    pub backend: WireBackend,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<WireError>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireBackend {
    pub id: String,
    pub generation: String,
    pub protocol: ProtocolVersion,
    pub capabilities: Vec<String>,
    pub observed_at_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Option<Value>,
}

/// The person's mark a request to `selected` may carry on its turn input:
/// `origin` to a backend that declares [`AGENT_PERSON_INPUT_CAPABILITY_V1`],
/// and none to one that doesn't, which would refuse the envelope member. A
/// request that carries it requires the capability.
pub fn declared_input_origin(
    selected: &SelectedProfile,
    origin: Option<AgentInputOriginV1>,
) -> Option<AgentInputOriginV1> {
    origin.filter(|_| {
        selected
            .profile
            .expected
            .capabilities
            .iter()
            .any(|capability| capability == AGENT_PERSON_INPUT_CAPABILITY_V1)
    })
}

pub const CLOUD_TASK_PRIVATE_CAPABILITY: &str = "agent_spawn.cloud_task_private.v1";
pub const WORK_LEVEL_CAPABILITY: &str = "agent_spawn.work_level.v1";

/// A work level and a confirmed task each require their own capability,
/// in addition to the provider or account choice.
pub fn launch_choice_capabilities(
    operation: &str,
    body: &Value,
) -> impl Iterator<Item = &'static str> + use<> {
    let by_level = matches!(
        operation,
        "agent_spawn.start" | "agent_spawn.suggest_provider"
    ) && body.get("workLevel").is_some();
    [
        launch_choice_capability(operation, body),
        by_level.then_some(WORK_LEVEL_CAPABILITY),
        (operation == "agent_spawn.start" && body.get("confirmedPromptDigest").is_some())
            .then_some(CLOUD_TASK_PRIVATE_CAPABILITY),
    ]
    .into_iter()
    .flatten()
}

/// Optional New inputs are negotiated in addition to the start operation.
/// Applying the concrete choice never asks the host to select again.
pub fn launch_choice_capability(operation: &str, body: &Value) -> Option<&'static str> {
    if operation != "agent_spawn.start" {
        return None;
    }
    if body["providerId"] == "auto" {
        return Some("agent_spawn.provider_choice.v1");
    }
    body.get("accountChoice")
        .map(|_| launch_account_capability(body))
}

/// The additional capability for an account-aware start. An older backend
/// can take the original exact login without this preview input. Only v3 may
/// take another account while the selected one has room, and says why.
pub fn launch_account_capability(body: &Value) -> &'static str {
    if body["accountChoice"] == "automatic" {
        "agent_spawn.account_choice.v3"
    } else if body["worktree"]["kind"] == "cloud"
        || body["executionProfile"]["kind"] != "credential_reference"
    {
        "agent_spawn.account_choice.v2"
    } else {
        "agent_spawn.account_choice.v1"
    }
}

/// One request line for `selected`. `input_origin`, the person's mark on
/// turn input, goes beside the body ([`declared_input_origin`]).
pub fn serialize_request(
    selected: &SelectedProfile,
    request_id: &str,
    operation: &str,
    body: &Value,
    required_capabilities: &[&str],
    input_origin: Option<AgentInputOriginV1>,
) -> Result<Vec<u8>, DureBackendTransportError> {
    let mut request = request_of(selected, request_id, operation, body, required_capabilities);
    request.header["connection"] = json!({ "mode": "persistent_v1" });
    if let Some(origin) = input_origin {
        request.header["inputOrigin"] = json!(origin);
    }
    let mut source = serde_json::to_vec(&request).map_err(|_| invalid_request())?;
    source.push(b'\n');
    if source.len() > MAX_REQUEST_BYTES {
        return Err(too_large());
    }
    Ok(source)
}

fn invalid_request() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_invalid_request",
        "the backend request could not be serialized",
    )
}

fn too_large() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_request_limit",
        "the backend request exceeded its byte bound",
    )
}

/// One bounded line. Borrow the body and reserve the entire frame before
/// writing any part of it. Wipe it on every exit, including cancellation.
pub fn serialize_request_alone(
    selected: &SelectedProfile,
    request_id: &str,
    operation: &str,
    body: &Value,
    required_capabilities: &[&str],
) -> Result<WipedBytes, DureBackendTransportError> {
    serialize_request_alone_in_scope(
        selected,
        request_id,
        operation,
        body,
        required_capabilities,
        None,
    )
}

/// When a decision survives a restart, also require this durable backend scope.
pub fn serialize_request_alone_in_scope(
    selected: &SelectedProfile,
    request_id: &str,
    operation: &str,
    body: &Value,
    required_capabilities: &[&str],
    scope_id: Option<&str>,
) -> Result<WipedBytes, DureBackendTransportError> {
    let mut request = request_of(selected, request_id, operation, body, required_capabilities);
    if let Some(scope) = scope_id {
        request.header["expected"]["scopeId"] = json!(scope);
    }
    let mut frame = WipedBytes::encode(&request, MAX_REQUEST_BYTES).map_err(|_| too_large())?;
    if frame.0.len() >= MAX_REQUEST_BYTES {
        return Err(too_large());
    }
    frame.0.push(b'\n');
    Ok(frame)
}

#[derive(Serialize)]
struct Request<'a> {
    #[serde(flatten)]
    header: Value,
    body: &'a Value,
}

fn request_of<'a>(
    selected: &SelectedProfile,
    request_id: &str,
    operation: &str,
    body: &'a Value,
    required_capabilities: &[&str],
) -> Request<'a> {
    let header = json!({
        "schemaVersion": 1,
        "apiVersion": BACKEND_PROTOCOL_API,
        "kind": BACKEND_REQUEST_KIND,
        "requestId": request_id,
        "operation": operation,
        "expected": {
            "backendId": selected.profile.expected.backend_id,
            "generation": selected.profile.expected.generation,
            "protocol": selected.profile.expected.protocol,
            "requiredCapabilities": required_capabilities
        }
    });
    Request { header, body }
}

pub fn request_id() -> Result<String, DureBackendTransportError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_request_id_unavailable",
            "a backend request id could not be generated",
        )
    })?;
    Ok(format!("app-{}", hex(&bytes)))
}

pub fn now_ms() -> Result<i64, DureBackendTransportError> {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| {
                DureBackendTransportError::new(
                    "backend_transport_clock_invalid",
                    "the system clock is invalid",
                )
            })?
            .as_millis(),
    )
    .map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_clock_invalid",
            "the system clock is invalid",
        )
    })
}

pub fn parse_response(
    source: &[u8],
    request_id: &str,
    selected: &SelectedProfile,
    required: &[&str],
) -> Result<DureBackendTransportResult, DureBackendTransportError> {
    let response: WireResponse = serde_json::from_slice(source).map_err(|_| {
        DureBackendTransportError::new(
            "backend_transport_malformed_response",
            "the backend response is malformed",
        )
    })?;
    if response.schema_version != 1
        || response.api_version != BACKEND_PROTOCOL_API
        || response.request_id != request_id
    {
        return Err(DureBackendTransportError::new(
            "backend_transport_handshake_mismatch",
            "the backend response does not match the selected profile",
        ));
    }
    validate_wire_backend(&response.backend, selected, required)?;
    match (response.kind.as_str(), response.result, response.error) {
        (BACKEND_RESPONSE_KIND, Some(result), None) => Ok(DureBackendTransportResult {
            schema_version: 1,
            backend_id: response.backend.id,
            backend_generation: response.backend.generation,
            command_approval: response
                .backend
                .capabilities
                .iter()
                .any(|cap| cap == "agent_spawn.command_approval.v1"),
            route_authority: route_authority::authority_for(selected),
            result,
        }),
        (BACKEND_ERROR_KIND, None, Some(error))
            if valid_token(&error.code, 128)
                && !error.message.is_empty()
                && error.message.len() <= 512 =>
        {
            Err(DureBackendTransportError::with_details(
                &error.code,
                &error.message,
                error.details,
            ))
        }
        _ => Err(DureBackendTransportError::new(
            "backend_transport_malformed_response",
            "the backend response is malformed",
        )),
    }
}

pub fn validate_wire_backend(
    backend: &WireBackend,
    selected: &SelectedProfile,
    required: &[&str],
) -> Result<(), DureBackendTransportError> {
    let observed_capabilities = backend.capabilities.iter().collect::<BTreeSet<_>>();
    // The same backend at another generation replaced the one pinned.
    if backend.id == selected.profile.expected.backend_id
        && backend.generation != selected.profile.expected.generation
    {
        return Err(DureBackendTransportError::backend_replaced());
    }
    if backend.id != selected.profile.expected.backend_id
        || compare_version(
            &backend.protocol,
            &selected.profile.expected.protocol.minimum,
        )
        .is_lt()
        || compare_version(
            &backend.protocol,
            &selected.profile.expected.protocol.maximum,
        )
        .is_gt()
        || backend.capabilities.len() > MAX_ACCEPTED_BACKEND_CAPABILITIES_V1
        || observed_capabilities.len() != backend.capabilities.len()
        || backend
            .capabilities
            .iter()
            .any(|capability| !valid_capability(capability))
        || required.iter().any(|capability| {
            !backend
                .capabilities
                .iter()
                .any(|observed| observed == capability)
        })
        || backend.observed_at_ms.abs_diff(now_ms()?) > MAX_CLOCK_SKEW_MS as u64
    {
        return Err(DureBackendTransportError::new(
            "backend_transport_handshake_mismatch",
            "the backend response does not match the selected profile",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::BufReader;

    use super::*;
    use crate::test_support::{response_for, ssh_selected};
    use crate::{PERSISTENT_CAPABILITY, ProfileEndpoint, read_bounded_line};

    #[test]
    fn confirming_a_cloud_task_requires_the_check_even_with_an_account_choice() {
        let start = "agent_spawn.start";
        let mut body = json!({"worktree":{"kind":"cloud"},"accountChoice":"fixed"});
        let needs = |body: &Value| launch_choice_capabilities(start, body).collect::<Vec<_>>();
        assert_eq!(needs(&body), ["agent_spawn.account_choice.v2"]);
        body["confirmedPromptDigest"] = json!("digest");
        assert_eq!(
            needs(&body),
            [
                "agent_spawn.account_choice.v2",
                "agent_spawn.cloud_task_private.v1"
            ]
        );
    }

    #[test]
    fn work_levels_require_both_choices_while_preparing_and_neither_when_applying() {
        let by_level = json!({"providerId":"auto","workLevel":{"kind":"medium"}});
        assert_eq!(
            launch_choice_capabilities("agent_spawn.start", &by_level).collect::<Vec<_>>(),
            ["agent_spawn.provider_choice.v1", WORK_LEVEL_CAPABILITY]
        );
        assert_eq!(
            launch_choice_capabilities("agent_spawn.suggest_provider", &by_level)
                .collect::<Vec<_>>(),
            [WORK_LEVEL_CAPABILITY]
        );
        let apply = json!({"providerId":"claude","model":"fixture","effort":"medium"});
        assert_eq!(
            launch_choice_capabilities("agent_spawn.start", &apply).count(),
            0
        );
        assert_eq!(
            launch_choice_capabilities("agent_spawn.status", &by_level).count(),
            0
        );
    }

    #[test]
    fn only_the_automatic_preparation_requests_provider_choice() {
        let start = "agent_spawn.start";
        let preview = json!({"providerId":"auto","prepareOnly":true});
        assert_eq!(
            launch_choice_capability(start, &preview),
            Some("agent_spawn.provider_choice.v1")
        );
        assert_eq!(
            launch_choice_capability("agent_spawn.status", &preview),
            None
        );
        let mut exact =
            json!({"providerId":"claude","executionProfile":{"kind":"provider_default"}});
        assert_eq!(launch_choice_capability(start, &exact), None);
        exact["accountChoice"] = json!("app_selected");
        assert_eq!(
            launch_choice_capability(start, &exact),
            Some(launch_account_capability(&exact))
        );
    }

    #[test]
    fn malformed_and_miscorrelated_responses_fail_closed() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let malformed = parse_response(
            b"not-json\n",
            "request-1",
            &selected,
            &["client_view.authority.read", PERSISTENT_CAPABILITY],
        )
        .unwrap_err();
        assert_eq!(malformed.code, "backend_transport_malformed_response");
        let source = response_for(
            &json!({ "requestId": "different-request" }),
            &selected.profile.expected.backend_id,
            &selected.profile.expected.generation,
        );
        let mismatch = parse_response(
            &source,
            "request-1",
            &selected,
            &["client_view.authority.read", PERSISTENT_CAPABILITY],
        )
        .unwrap_err();
        assert_eq!(mismatch.code, "backend_transport_handshake_mismatch");
    }

    #[tokio::test]
    async fn bounded_line_rejects_eof_without_a_frame() {
        let mut reader = BufReader::new(&b"{}"[..]);
        let error = read_bounded_line(&mut reader).await.unwrap_err();
        assert_eq!(error.code, "backend_transport_eof");
    }
}
