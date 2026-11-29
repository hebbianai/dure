pub(crate) use dure_session_runtime::{
    project_checkout_advance, ManagedCreateAdvanceCommandResolution,
};
use hmux_client::{PermissionMode, TerminalDefaultColors};
use serde::Deserialize;
use std::collections::BTreeMap;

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
    pub(crate) terminal_env: Option<BTreeMap<String, Option<String>>>,
    pub(crate) terminal_default_colors: TerminalDefaultColors,
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_session_runtime::ManagedCreateRetrySameReason;

    #[test]
    fn managed_create_accepts_initial_prompt_as_launch_material() {
        let payload = serde_json::json!({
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
            "terminalEnv": null,
            "terminalDefaultColors": {
                "foregroundRgb": 16777215,
                "backgroundRgb": 0
            }
        });

        serde_json::from_value::<ManagedCreateCommandPayload>(payload)
            .expect("initial prompt belongs to the managed create payload");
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
