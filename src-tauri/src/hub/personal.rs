//! The windows' way to the person's personal workspace (#2651), on this
//! computer's backend or on a server's. This computer's takes the `team.*`
//! operations as they are: it is the workspace's host, and nobody else is in
//! it, so there is nothing for this app to check or sign, and a window reads
//! the answers as the backend gave them. What goes to a server and comes
//! back is checked ([`server_workspace`](super::server_workspace)). Only a
//! full window of the app's own asks.

use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter as _, Webview};

use super::backend_hub::BackendHub;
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
        }
    }
}

/// Sends `body` to the `operation` of `backend` and gives back its answer: a
/// refusal of the workspace's rules is an answer too. A switch turned tells
/// every window.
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
    caller(&webview)?;
    if !backend.is_this_computer() {
        return backend.ask_server(&app, operation, &body).await;
    }
    if !body.is_object() {
        return Err(TeamError::not_allowed());
    }
    let turning_off = operation == PersonalOperation::Switch && body["on"] == false;
    let hub = BackendHub::local(&app).map_err(|_| TeamError::unreachable())?;
    let answer = hub
        .team(operation.name(), body)
        .await
        .map_err(|error| failed(error.wire_code(), turning_off))?;
    if operation == PersonalOperation::Switch {
        if let Err(error) = app.emit(EVENT, &answer["personal"]) {
            eprintln!("[hub] Could not tell the windows about the personal workspace: {error}");
        }
    }
    Ok(answer)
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
        "team_upload_too_large" => TeamError::hosting("upload_too_large"),
        "team_upload_unknown" | "team_upload_part_invalid" | "team_upload_mismatch" => {
            TeamError::hosting("upload_lost")
        }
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
    use super::*;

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
        let read: PersonalOperation = serde_json::from_value(serde_json::json!("watch")).unwrap();
        assert_eq!(read, PersonalOperation::Watch);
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
        assert_eq!(because("team_upload_too_large"), Some("upload_too_large"));
        for code in [
            "team_upload_unknown",
            "team_upload_part_invalid",
            "team_upload_mismatch",
        ] {
            assert_eq!(because(code), Some("upload_lost"), "{code}");
        }
        assert_eq!(failed("team_not_hosted", false), TeamError::unreachable());
    }
}
