pub(crate) use dure_session_runtime::{
    project_checkout_advance, ManagedCreateAdvanceCommandResolution,
};
use hmux_client::{PermissionMode, TerminalDefaultColors, TerminalEnvironment};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ManagedCreateCommandPayload {
    #[serde(default)]
    pub(crate) replace_current: bool,
    pub(crate) idempotency_key: String,
    pub(crate) session_id: String,
    pub(crate) workspace_id: String,
    pub(crate) provider_id: String,
    pub(crate) conversation_id: Option<String>,
    pub(crate) permission_mode: PermissionMode,
    pub(crate) credential_id: Option<String>,
    pub(crate) credential_directory: Option<String>,
    pub(crate) credential_generation: Option<u64>,
    pub(crate) cwd: String,
    pub(crate) command: String,
    #[serde(default)]
    pub(crate) initial_prompt: Option<String>,
    pub(crate) rows: u16,
    pub(crate) columns: u16,
    /// `TerminalEnvironment`'s `Debug` shows the variables by name alone.
    pub(crate) terminal_env: Option<TerminalEnvironment>,
    pub(crate) terminal_default_colors: TerminalDefaultColors,
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_session_runtime::ManagedCreateRetrySameReason;

    fn payload(terminal_env: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "idempotencyKey": "create-1",
            "sessionId": "session-1",
            "workspaceId": "workspace-1",
            "providerId": "codex",
            "conversationId": null,
            "permissionMode": "default",
            "credentialId": null,
            "credentialDirectory": null,
            "credentialGeneration": null,
            "cwd": "/tmp",
            "command": "codex",
            "initialPrompt": "ship it",
            "rows": 24,
            "columns": 80,
            "terminalEnv": terminal_env,
            "terminalDefaultColors": {
                "foregroundRgb": 16777215,
                "backgroundRgb": 0
            }
        })
    }

    #[test]
    fn managed_create_accepts_initial_prompt_as_launch_material() {
        serde_json::from_value::<ManagedCreateCommandPayload>(payload(serde_json::Value::Null))
            .expect("initial prompt belongs to the managed create payload");
    }

    /// The terminal environment reads from the same JSON as before, and the
    /// payload shows it by name alone.
    #[test]
    fn a_payloads_terminal_environment_shows_its_names_alone() {
        let payload = serde_json::from_value::<ManagedCreateCommandPayload>(payload(
            serde_json::json!({ "COLORTERM": "fixture-secret-colorterm", "NO_COLOR": null }),
        ))
        .unwrap();
        let environment = payload.terminal_env.as_ref().unwrap();
        assert_eq!(
            environment.values().get("COLORTERM"),
            Some(&Some("fixture-secret-colorterm".to_owned()))
        );
        assert_eq!(environment.values().get("NO_COLOR"), Some(&None));
        for shown in [format!("{payload:?}"), format!("{payload:#?}")] {
            assert!(
                shown.contains("COLORTERM") && shown.contains("NO_COLOR"),
                "{shown}"
            );
            assert!(!shown.contains("fixture-secret-colorterm"), "{shown}");
        }
    }

    /// A variable the policy refuses is no parse error: the payload reads, and
    /// the check the create command runs refuses it with exactly what the old
    /// conversion, `TerminalEnvironment::new`, said.
    #[test]
    fn a_payload_with_a_refused_variable_reads_and_is_refused_as_before() {
        let payload = serde_json::from_value::<ManagedCreateCommandPayload>(payload(
            serde_json::json!({ "PATH": "/opt/bin" }),
        ))
        .expect("a refused variable is no parse error");
        let refused = payload
            .terminal_env
            .unwrap_or_default()
            .validate()
            .map_err(|error| error.to_string())
            .unwrap_err();
        let before = TerminalEnvironment::new(std::collections::BTreeMap::from([(
            "PATH".to_owned(),
            Some("/opt/bin".to_owned()),
        )]))
        .unwrap_err()
        .to_string();
        assert_eq!(refused, before);
        assert_eq!(refused, "unsupported terminal environment override: PATH");
    }

    #[test]
    fn serialization_keeps_one_exhaustive_discriminator_for_every_transport() {
        let current = ManagedCreateAdvanceCommandResolution::Current { receipt: "receipt" };
        let retry = ManagedCreateAdvanceCommandResolution::<&str>::retry_same(
            ManagedCreateRetrySameReason::Pending,
            "hmux_managed_create_pending",
            "still pending",
        );

        assert_eq!(
            serde_json::to_value(current).unwrap(),
            serde_json::json!({ "state": "current", "receipt": "receipt" })
        );
        assert_eq!(
            serde_json::to_value(retry).unwrap(),
            serde_json::json!({
                "state": "retry_same",
                "reason": "pending",
                "code": "hmux_managed_create_pending",
                "message": "still pending"
            })
        );
    }
}
