use std::collections::BTreeMap;
use std::sync::LazyLock;

pub(super) fn operation_body_capability(
    operation: &str,
    body: &serde_json::Value,
) -> Option<&'static str> {
    if operation == "browser.resource"
        && matches!(
            body.get("kind").and_then(serde_json::Value::as_str),
            Some("profile_recover" | "profile_recovery_status")
        )
    {
        Some("browser.profile_recovery.v1")
    } else if operation == "provider_recovery.put" && body.get("groups").is_some() {
        // A backend with recovery groups also has account recovery and
        // continuing after a reset.
        Some("account_recovery.boundary.v1")
    } else if operation == "provider_recovery.put" && body.get("continueAfterReset").is_some() {
        // A backend with this switch also has account recovery.
        Some("account_recovery.continue_after_reset.v1")
    } else if operation == "agent_conversation.read_provider_history" && body.get("after").is_some()
    {
        // A backend that reads a gap's history also reads older history.
        Some("agent_conversation.read_provider_history.after.v1")
    } else if operation == "schedule.put"
        && body.pointer("/runTemplate/interactionPreference").is_some()
    {
        // A backend with a recorded interface also has project-root runs.
        Some("schedule.interaction_preference_v1")
    } else if operation == "schedule.put"
        && body
            .pointer("/runTemplate/worktree/kind")
            .and_then(serde_json::Value::as_str)
            == Some("project_root")
    {
        Some("schedule.worktree_project_root_v1")
    } else if matches!(operation, "schedule.occurrences" | "schedule.inspect")
        && body
            .get("includeRuntime")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        Some("schedule.runtime_observation_v1")
    } else {
        operation_capability(operation)
    }
}

/// The operations the app's windows send, with the capability the backend has
/// to declare for each. The frontend takes the type of an operation's name
/// from the same file (`src/lib/ipc/dureBackend.ts`), so a screen can't send
/// one that is missing here.
#[derive(serde::Deserialize)]
struct WindowOperations {
    screens: BTreeMap<String, String>,
    /// Sent by the QA pages of a development build alone.
    qa: BTreeMap<String, String>,
}

static WINDOW_OPERATIONS: LazyLock<WindowOperations> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../src/contracts/windowBackendOperations.json"
    ))
    .expect("the list of window operations is an object of names")
});

/// The capability of an operation a window may send.
pub(super) fn window_operation_capability(operation: &str) -> Option<&'static str> {
    let qa = WINDOW_OPERATIONS.qa.get(operation).filter(|_| cfg!(debug_assertions));
    WINDOW_OPERATIONS.screens.get(operation).or(qa).map(String::as_str)
}

/// The capability of an operation a window may send, or of one the app sends
/// itself.
pub(super) fn operation_capability(operation: &str) -> Option<&'static str> {
    if let Some(capability) = window_operation_capability(operation) {
        return Some(capability);
    }
    match operation {
        // A backend that predates the question refuses it, and a launch then
        // starts without the answer.
        "agent_runtime.conversation_account.inspect" => Some("agent_runtime.projection.inspect"),
        // The phone hub's operations share one slot; `phone_hub.status`
        // lists what it speaks inside it (`phone_hub.rs`).
        "phone_hub.status"
        | "phone_hub.enable"
        | "phone_hub.pair"
        | "phone_hub.draw_code"
        | "phone_hub.withdraw_code"
        | "phone_hub.devices"
        | "phone_hub.revoke"
        | "phone_hub.alert"
        | "phone_hub.start_over"
        | "phone_hub.team_create"
        | "phone_hub.team_seal"
        | "phone_hub.team_list"
        | "phone_hub.team_freeze"
        | "phone_hub.team_unfreeze"
        | "phone_hub.team_delete" => Some("phone_hub.v1"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_phone_hub_operations_need_its_one_capability() {
        for operation in [
            "phone_hub.status",
            "phone_hub.enable",
            "phone_hub.pair",
            "phone_hub.draw_code",
            "phone_hub.withdraw_code",
            "phone_hub.devices",
            "phone_hub.revoke",
            "phone_hub.alert",
            "phone_hub.start_over",
            "phone_hub.team_create",
            "phone_hub.team_seal",
            "phone_hub.team_list",
            "phone_hub.team_freeze",
            "phone_hub.team_unfreeze",
            "phone_hub.team_delete",
        ] {
            assert_eq!(super::operation_capability(operation), Some("phone_hub.v1"));
        }
        // The app never turns the backend's hub off: removing a device is
        // the only off switch it offers.
        assert_eq!(super::operation_capability("phone_hub.disable"), None);
    }

    #[test]
    fn schedule_runtime_observation_requires_explicit_compatible_read() {
        for operation in ["schedule.occurrences", "schedule.inspect"] {
            assert_eq!(
                super::operation_body_capability(
                    operation,
                    &serde_json::json!({"includeRuntime": true})
                ),
                Some("schedule.runtime_observation_v1")
            );
            assert_eq!(
                super::operation_body_capability(operation, &serde_json::json!({})),
                Some(operation)
            );
        }
    }
    use super::operation_capability;

    #[test]
    fn profile_recovery_requires_capability_without_changing_existing_browser_requests() {
        for kind in ["profile_recover", "profile_recovery_status"] {
            assert_eq!(
                super::operation_body_capability(
                    "browser.resource",
                    &serde_json::json!({"kind":kind})
                ),
                Some("browser.profile_recovery.v1")
            );
        }
        assert_eq!(
            super::operation_body_capability(
                "browser.resource",
                &serde_json::json!({"kind":"profile_list"})
            ),
            Some("browser.resource.v1")
        );
    }

    #[test]
    fn project_root_schedules_require_new_capability_but_omission_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {"worktree": {"kind": "project_root"}}})
            ),
            Some("schedule.worktree_project_root_v1")
        );
        assert_eq!(
            operation_body_capability("schedule.put", &serde_json::json!({"runTemplate": {}})),
            Some("schedule.put")
        );
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {"worktree": {"kind": "dedicated"}}})
            ),
            Some("schedule.put")
        );
    }

    #[test]
    fn continuing_after_a_reset_requires_its_capability_but_omission_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"enabled": false, "continueAfterReset": true})
            ),
            Some("account_recovery.continue_after_reset.v1")
        );
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"enabled": true})
            ),
            Some("account_recovery.v1")
        );
        // Groups need the backend that keeps to the organization boundary.
        assert_eq!(
            operation_body_capability(
                "provider_recovery.put",
                &serde_json::json!({"continueAfterReset": true, "groups": []})
            ),
            Some("account_recovery.boundary.v1")
        );
        // Keeping one agent on its account is part of the same boundary.
        for operation in ["agent_recovery.pin.get", "agent_recovery.pin.put"] {
            assert_eq!(
                operation_body_capability(operation, &serde_json::json!({})),
                Some("account_recovery.boundary.v1"),
                "{operation}"
            );
        }
    }

    #[test]
    fn reading_a_gap_requires_its_capability_but_older_history_stays_compatible() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "agent_conversation.read_provider_history",
                &serde_json::json!({"before": 9000, "after": 4000})
            ),
            Some("agent_conversation.read_provider_history.after.v1")
        );
        assert_eq!(
            operation_body_capability(
                "agent_conversation.read_provider_history",
                &serde_json::json!({"before": 9000})
            ),
            Some("agent_conversation.read_provider_history")
        );
    }

    #[test]
    fn a_recorded_schedule_interface_requires_its_capability() {
        use super::operation_body_capability;
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {"interactionPreference": "native_cli"}})
            ),
            Some("schedule.interaction_preference_v1")
        );
        assert_eq!(
            operation_body_capability(
                "schedule.put",
                &serde_json::json!({"runTemplate": {
                    "interactionPreference": "native_cli",
                    "worktree": {"kind": "project_root"}
                }})
            ),
            Some("schedule.interaction_preference_v1")
        );
    }

    #[test]
    fn browser_resources_negotiate_the_existing_domain_capability() {
        assert_eq!(
            operation_capability("browser.resource"),
            Some("browser.resource.v1")
        );
        assert_eq!(operation_capability("browser.force"), None);
    }

    #[test]
    fn schedule_operations_negotiate_exact_capabilities() {
        for operation in [
            "schedule.list",
            "schedule.put",
            "schedule.run_once",
            "schedule.occurrences",
            "schedule.inspect",
        ] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(operation_capability("schedule.force"), None);
    }
}
