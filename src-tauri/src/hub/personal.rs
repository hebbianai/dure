//! The windows' way to the person's personal workspace (#2651), on this
//! computer's backend or on a server's. This computer's takes the `team.*`
//! operations as they are: it is the workspace's host, and nobody else is in
//! it, so there is nothing for this app to check or sign, and a window reads
//! the answers as the backend gave them. What goes to a server and comes
//! back is checked ([`server_workspace`](super::server_workspace)). Only a
//! full window of the app's own asks.

use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter as _, Manager as _, Webview};

use super::backend_hub::BackendHub;
use super::commands::HubState;
use super::server_workspace::Backend;
use crate::team::commands::{caller, TeamError};

/// What every window hears after a window turned the workspace on or off:
/// the backend's word on it, as `team.status` gives it.
const EVENT: &str = "hub://personal-switch";

/// One of the backend's operations on the personal workspace.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PersonalOperation {
    Status,
    Switch,
    Query,
    Command,
    Watch,
    Agents,
    /// The person's conversation with one agent, for them to write first.
    Open,
    /// A step of sending a file there, in parts.
    Upload,
    /// A part of a file that a message there carries.
    File,
    /// A password, key or code the person gives one command of an agent's
    /// (#2843): this computer's backend only.
    Secret,
}

impl PersonalOperation {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Status => "team.status",
            Self::Switch => "team.personal_switch",
            Self::Query => "team.personal_query",
            Self::Command => "team.personal_command",
            Self::Watch => "team.personal_watch",
            Self::Agents => "team.personal_agents",
            Self::Open => "team.personal_open",
            Self::Upload => "team.personal_upload",
            Self::File => "team.personal_file",
            Self::Secret => "team.personal_secret",
        }
    }
}

/// Sends `body` to the `operation` of `backend` and gives back its answer: a
/// refusal of the workspace's rules is an answer too. Windows that watch
/// the same server at once are given one answer
/// ([`HeldWatches`](super::held_watches::HeldWatches)).
///
/// A window names the backend with every request, this computer's as well. One
/// it forgot to name is refused: taken for this computer's, where every
/// operation is allowed, it would do what was never checked.
#[tauri::command]
pub async fn hub_personal(
    app: AppHandle,
    webview: Webview,
    backend: Backend,
    operation: PersonalOperation,
    body: Value,
) -> Result<Value, TeamError> {
    let mut guarded = dure_backend_client::Wiped::request(operation.name(), body);
    caller(&webview)?;
    let Some(place) = place(&backend, operation, &guarded.0) else {
        return ask(&app, &backend, operation, &mut guarded.0).await;
    };
    // What this window asks is checked, whether it asks or not.
    backend.check(operation, &guarded.0)?;
    let (app, backend) = (&app, &backend);
    let asked = move |mut body: Value| async move { ask(app, backend, operation, &mut body).await };
    let hub = app.state::<HubState>();
    hub.watches.join(place, guarded.take(), asked).await
}

/// What `backend` answers `operation`. A switch turned tells every window.
async fn ask(
    app: &AppHandle,
    backend: &Backend,
    operation: PersonalOperation,
    body: &mut Value,
) -> Result<Value, TeamError> {
    if !backend.is_this_computer() {
        return backend.ask_server(app, operation, body).await;
    }
    // What names a kept value is this app's native side's to say (`kept_values`).
    if !body.is_object() || body.get("kept").is_some() || body.get("endKept").is_some() {
        return Err(TeamError::not_allowed());
    }
    let hub = BackendHub::local(app).map_err(|_| TeamError::unreachable())?;
    let failure = Failure::for_request(operation, body);
    let answer = hub
        .team(operation.name(), body.take())
        .await
        .map_err(|error| failure.of(error.wire_code()))?;
    if operation == PersonalOperation::Switch {
        if let Err(error) = app.emit(EVENT, &answer["personal"]) {
            eprintln!("[hub] Could not tell the windows about the personal workspace: {error}");
        }
    }
    Ok(answer)
}

/// Where windows' watches of a server meet: the backend, the person, and
/// what they ask for but from where. `None` for any other operation, and for
/// this computer's backend, which is reached without signing in: they go on
/// their own.
fn place(backend: &Backend, operation: PersonalOperation, body: &Value) -> Option<String> {
    if operation != PersonalOperation::Watch || backend.is_this_computer() {
        return None;
    }
    let mut asked = body.clone();
    if let Some(fields) = asked.as_object_mut() {
        fields.remove("cursor");
    }
    Some(backend.asking(&asked))
}

/// Only these facts are needed after handing the body to the transport.
pub(super) struct Failure {
    secret: bool,
    giving: bool,
    turning_off: bool,
}

impl Failure {
    pub(super) fn for_request(operation: PersonalOperation, body: &Value) -> Self {
        let secret = operation == PersonalOperation::Secret;
        Self {
            secret,
            giving: secret && (body.get("give").is_some() || body.get("sendFirst").is_some()),
            turning_off: operation == PersonalOperation::Switch && body["on"] == false,
        }
    }

    pub(super) fn of(&self, code: &str) -> TeamError {
        match code {
            "backend_transport_peer_untrusted" if self.giving => {
                TeamError::hosting("secret_not_sent")
            }
            "team_refused" | "team_request_invalid" if self.secret => TeamError::host_error(),
            code => failed(code, self.turning_off),
        }
    }
}

/// Why the backend did not answer, as a window says it. Off and storage are
/// the person's to see; a backend from before an operation needs an update;
/// anything else, such as a backend that is just starting to host, is tried
/// again. Turned off and not saved, it is off all the same until the backend
/// reads what was kept before.
pub(super) fn failed(code: &str, turning_off: bool) -> TeamError {
    match code {
        "team_personal_off" => TeamError::hosting("personal_off"),
        "team_storage_failed" | "team_personal_unavailable" => TeamError::hosting("storage"),
        "team_switch_not_kept" if turning_off => TeamError::hosting("personal_switch_off"),
        "team_switch_not_kept" => TeamError::hosting("switch"),
        "team_agent_unknown" => TeamError::hosting("agent_unknown"),
        "team_upload_busy" => TeamError::hosting("upload_busy"),
        "team_upload_lost" => TeamError::hosting("upload_lost"),
        "team_operation_unknown"
        | "team_request_invalid"
        | "backend_transport_operation_unsupported"
        | "backend_transport_capability_missing"
        | "backend_transport_profile_capability_missing" => TeamError::hosting("update"),
        _ => TeamError::unreachable(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn failed_for(operation: PersonalOperation, code: &str, body: &Value) -> TeamError {
        Failure::for_request(operation, body).of(code)
    }

    /// Each operation reaches the backend under its own name, and each name
    /// is one the transport lets a window send, asking for `team.v1`.
    #[test]
    fn each_operation_is_one_a_window_may_send() {
        let operations = [
            PersonalOperation::Status,
            PersonalOperation::Switch,
            PersonalOperation::Query,
            PersonalOperation::Command,
            PersonalOperation::Watch,
            PersonalOperation::Agents,
            PersonalOperation::Open,
            PersonalOperation::Upload,
            PersonalOperation::File,
        ];
        for operation in operations {
            let name = operation.name();
            assert_eq!(
                crate::dure_backend_transport::operation_capability(name),
                Some("team.v1"),
                "{name}"
            );
        }
        // A backend from before it lacks its capability, so the transport
        // refuses it before anything is sent.
        assert_eq!(
            crate::dure_backend_transport::operation_capability(PersonalOperation::Secret.name()),
            Some("team.personal_secret.v1"),
        );
        // A secret's refusal says that it was not done, not that the
        // backend is out of reach or out of date; a backend from before it
        // still asks for an update.
        let said = |operation, code| {
            let error = failed_for(operation, code, &Value::Null);
            (error.code, error.because)
        };
        let not_done = TeamError::host_error();
        let update = TeamError::hosting("update");
        for code in ["team_refused", "team_request_invalid"] {
            assert_eq!(said(PersonalOperation::Secret, code), (not_done.code, None));
            let other = failed(code, false);
            assert_eq!(
                said(PersonalOperation::Query, code),
                (other.code, other.because)
            );
        }
        assert_eq!(
            said(
                PersonalOperation::Secret,
                "backend_transport_capability_missing"
            ),
            (update.code, update.because),
        );
        let read: PersonalOperation = serde_json::from_value(serde_json::json!("watch")).unwrap();
        assert_eq!(read, PersonalOperation::Watch);
    }

    #[test]
    fn a_give_stopped_before_writing_tells_the_person_nothing_was_sent() {
        let refused = |body| {
            failed_for(
                PersonalOperation::Secret,
                "backend_transport_peer_untrusted",
                &body,
            )
        };
        assert_eq!(
            refused(json!({"give": {}})).because,
            Some("secret_not_sent")
        );
        assert_eq!(
            refused(json!({"sendFirst":{}})).because,
            Some("secret_not_sent")
        );
        assert_ne!(
            refused(json!({"takeBack": {}})).because,
            Some("secret_not_sent")
        );
        assert_eq!(
            failed_for(
                PersonalOperation::Secret,
                "backend_transport_eof",
                &json!({"give": {}})
            )
            .because,
            None
        );
    }

    /// The person reads why in their words: off, storage and an older
    /// backend by their own reasons, anything else as unreachable.
    #[test]
    fn a_failure_is_told_by_its_reason() {
        let because = |code: &str| failed(code, false).because;
        assert_eq!(because("team_personal_off"), Some("personal_off"));
        assert_eq!(because("team_personal_unavailable"), Some("storage"));
        assert_eq!(because("team_operation_unknown"), Some("update"));
        assert_eq!(
            because("backend_transport_capability_missing"),
            Some("update")
        );
        assert_eq!(
            failed("team_switch_not_kept", true).because,
            Some("personal_switch_off")
        );
        assert_eq!(because("team_switch_not_kept"), Some("switch"));
        assert_eq!(because("team_agent_unknown"), Some("agent_unknown"));
        assert_eq!(because("team_upload_busy"), Some("upload_busy"));
        assert_eq!(because("team_upload_lost"), Some("upload_lost"));
        assert_eq!(failed("team_not_hosted", false), TeamError::unreachable());
    }

    /// Only a server's watch is shared, and windows meet at it whatever their
    /// cursors: the same backend, person and limit.
    #[test]
    fn windows_meet_at_a_watch_of_one_server_whatever_their_cursors() {
        let backend = |backend: Value| serde_json::from_value::<Backend>(backend).unwrap();
        let mine = backend(json!({ "profile": "ssh-build", "person": "prn-me" }));
        let from = |cursor: &str| json!({ "cursor": cursor, "limit": 100 });
        let watch = |body: Value| place(&mine, PersonalOperation::Watch, &body);
        let shared = watch(from("c-1"));
        assert!(shared.is_some());
        assert_eq!(watch(from("c-2")), shared);
        assert_eq!(watch(json!({ "limit": 100 })), shared);
        assert_ne!(watch(json!({ "cursor": "c-1", "limit": 50 })), shared);
        let here = backend(json!({ "profile": "local" }));
        assert_eq!(place(&here, PersonalOperation::Watch, &from("c-1")), None);
        let theirs = backend(json!({ "profile": "ssh-other", "person": "prn-me" }));
        assert_ne!(
            place(&theirs, PersonalOperation::Watch, &from("c-1")),
            shared
        );
        for operation in [
            PersonalOperation::Query,
            PersonalOperation::Command,
            PersonalOperation::Status,
        ] {
            assert_eq!(place(&mine, operation, &from("c-1")), None, "{operation:?}");
        }
    }
}
