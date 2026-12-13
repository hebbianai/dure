//! Which capability a backend declares for each operation a request can
//! carry. The transport refuses an operation whose capability the selected
//! profile lacks before sending anything, so these tables are also the whole
//! of what this app can ask a backend for.

use serde_json::Value;

/// A request whose body asks for more than its operation's capability.
struct BodyCapability {
    operations: &'static [&'static str],
    applies: fn(&Value) -> bool,
    capability: &'static str,
}

/// In order: the first that applies wins.
const BODY_CAPABILITIES: &[BodyCapability] = &[
    BodyCapability {
        operations: &["browser.resource"],
        applies: |body| {
            matches!(
                body.get("kind").and_then(Value::as_str),
                Some("profile_recover" | "profile_recovery_status")
            )
        },
        capability: "browser.profile_recovery.v1",
    },
    // A backend with recovery groups also has account recovery and
    // continuing after a reset.
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| body.get("groups").is_some(),
        capability: "account_recovery.boundary.v1",
    },
    // A backend with this switch also has account recovery.
    BodyCapability {
        operations: &["provider_recovery.put"],
        applies: |body| body.get("continueAfterReset").is_some(),
        capability: "account_recovery.continue_after_reset.v1",
    },
    // A backend that reads a gap's history also reads older history.
    BodyCapability {
        operations: &["agent_conversation.read_provider_history"],
        applies: |body| body.get("after").is_some(),
        capability: "agent_conversation.read_provider_history.after.v1",
    },
    // A backend with a recorded interface also has project-root runs.
    BodyCapability {
        operations: &["schedule.put"],
        applies: |body| body.pointer("/runTemplate/interactionPreference").is_some(),
        capability: "schedule.interaction_preference_v1",
    },
    BodyCapability {
        operations: &["schedule.put"],
        applies: |body| {
            body.pointer("/runTemplate/worktree/kind")
                .and_then(Value::as_str)
                == Some("project_root")
        },
        capability: "schedule.worktree_project_root_v1",
    },
    BodyCapability {
        operations: &["schedule.occurrences", "schedule.inspect"],
        applies: |body| body.get("includeRuntime").and_then(Value::as_bool) == Some(true),
        capability: "schedule.runtime_observation_v1",
    },
];

/// Each operation and the capability a backend declares for it, one row each.
#[rustfmt::skip]
const OPERATION_CAPABILITIES: &[(&str, &str)] = &[
    ("agent_runtime.native.read", "agent_runtime.native.read"),
    ("agent_runtime.native.input", "agent_runtime.native.input"),
    ("agent_runtime.native.answer", "agent_runtime.native.answer"),
    ("backend.scope", "backend.scope.v1"),
    ("backend.release", "backend.release.v1"),
    // Every backend answers it; a profile that predates `backend.release`
    // is asked this to learn whether its backend can be reached.
    ("backend.ping", super::PERSISTENT_CAPABILITY),
    ("workspace_environment.invoke", "workspace_environment.v1"),
    ("agent_goal.get", "agent_goal.v1"),
    ("agent_goal.put", "agent_goal.v1"),
    ("agent_manager.links", "agent_manager.v1"),
    ("agent_manager.choose", "agent_manager.v1"),
    ("provider_recovery.get", "account_recovery.v1"),
    ("provider_recovery.put", "account_recovery.v1"),
    ("provider_recovery.observe_usage", "account_recovery.v1"),
    ("agent_recovery.read", "account_recovery.v1"),
    ("agent_recovery.waits", "account_recovery.waits.v1"),
    ("agent_recovery.pin.get", "account_recovery.boundary.v1"),
    ("agent_recovery.pin.put", "account_recovery.boundary.v1"),
    ("browser.resource", "browser.resource.v1"),
    ("slack.connector", "slack.connector.v1"),
    ("agent_conversation.answer_pending", "agent_conversation.answer_pending"),
    ("agent_conversation.inspect", "agent_conversation.inspect"),
    ("agent_conversation.interrupt_turn", "agent_conversation.interrupt_turn"),
    ("agent_conversation.read", "agent_conversation.read.v7"),
    ("agent_conversation.read_provider_history", "agent_conversation.read_provider_history"),
    ("agent_conversation.read_queue", "agent_conversation.read_queue"),
    ("agent_conversation.inspect_input", "agent_conversation.inspect_input"),
    ("agent_conversation.recover", "agent_conversation.recover"),
    ("agent_conversation.start_turn", "agent_conversation.start_turn"),
    ("agent_conversation.continue_turn", "agent_conversation.continue_turn"),
    ("agent_conversation.enqueue_turn", "agent_conversation.enqueue_turn"),
    ("agent_conversation.cancel_queued_turn", "agent_conversation.cancel_queued_turn"),
    ("agent_conversation.steer_turn", "agent_conversation.steer_turn"),
    ("agent_spawn.apply", "agent_spawn.apply"),
    ("agent_spawn.preview", "agent_spawn.preview.v2"),
    ("agent_spawn.list", "agent_spawn.list"),
    ("agent_spawn.parents", "agent_spawn.parents.v1"),
    ("agent_spawn.status", "agent_spawn.status"),
    ("agent_runtime.inspect", "agent_runtime.inspect"),
    ("agent_runtime.native_rehost.reconcile", "agent_runtime.native_rehost.reconcile"),
    ("agent_runtime.native_resume.publish", "agent_runtime.native_resume.publish"),
    // A backend that predates the question refuses it, and a launch then
    // starts without the answer.
    ("agent_runtime.projection.inspect", "agent_runtime.projection.inspect"),
    ("agent_runtime.conversation_account.inspect", "agent_runtime.projection.inspect"),
    ("agent_runtime.repair", "agent_runtime.repair"),
    ("agent_runtime.repair_intent.inspect.v1", "agent_runtime.repair_intent.inspect.v1"),
    ("agent_runtime.stop", "agent_runtime.stop"),
    ("agent_runtime.remove", "agent_runtime.remove"),
    ("agent_runtime.project_move.preview.v1", "agent_runtime.project_move.preview.v1"),
    ("agent_runtime.project_move.apply.v1", "agent_runtime.project_move.apply.v1"),
    ("agent_runtime.transition", "agent_runtime.transition"),
    ("agent_runtime.hibernate", "agent_runtime.hibernate"),
    ("agent_runtime.wake", "agent_runtime.wake"),
    ("agent_runtime.idle.inspect", "agent_runtime.idle.inspect"),
    ("agent_checkpoint.binding.ensure", "agent_checkpoint.binding.ensure"),
    ("client_view.authority.read", "client_view.authority.read"),
    ("client_view.generation.advance", "client_view.generation.advance"),
    ("client_view.read", "client_view.read"),
    ("client_view.write", "client_view.write"),
    ("dispatch.stop.apply", "dispatch.stop.apply"),
    ("dispatch.stop.preview", "dispatch.stop.preview"),
    ("dispatch.stop.status", "dispatch.stop.status"),
    ("orchestration.invoke", "orchestration.invoke"),
    ("projects.list", "projects.list"),
    ("projects.register", "projects.register"),
    ("projects.show", "projects.show"),
    ("provider_catalog.read", "provider_catalog.read"),
    ("provider_launch_defaults.get", "provider_launch_defaults.get"),
    ("provider_launch_defaults.put", "provider_launch_defaults.put"),
    // A backend that predates the selection record refuses the operation,
    // which costs only Runs started while the app is closed.
    ("provider_credential_profile.register", "provider_credential_profile.register"),
    ("provider_credential_profile.select", "provider_credential_profile.register"),
    ("schedule.list", "schedule.list"),
    ("schedule.show", "schedule.show"),
    ("schedule.put", "schedule.put"),
    ("schedule.delete", "schedule.delete"),
    ("schedule.run_once", "schedule.run_once"),
    ("schedule.occurrences", "schedule.occurrences"),
    ("schedule.inspect", "schedule.inspect"),
    ("workflow.delegate_once", "workflow.delegate_once"),
    ("workflow.delegate_once.complete", "workflow.delegate_once.complete"),
    ("workflow.delegate_once.show", "workflow.delegate_once.show"),
    // The phone hub's operations share one slot; `phone_hub.status`
    // lists what it speaks inside it (`phone_hub.rs`).
    ("phone_hub.status", "phone_hub.v1"),
    ("phone_hub.enable", "phone_hub.v1"),
    ("phone_hub.pair", "phone_hub.v1"),
    ("phone_hub.draw_code", "phone_hub.v1"),
    ("phone_hub.withdraw_code", "phone_hub.v1"),
    ("phone_hub.devices", "phone_hub.v1"),
    ("phone_hub.revoke", "phone_hub.v1"),
    ("phone_hub.alert", "phone_hub.v1"),
    ("phone_hub.start_over", "phone_hub.v1"),
    ("phone_hub.team_create", "phone_hub.v1"),
    ("phone_hub.team_seal", "phone_hub.v1"),
    ("phone_hub.team_list", "phone_hub.v1"),
    ("phone_hub.team_freeze", "phone_hub.v1"),
    ("phone_hub.team_unfreeze", "phone_hub.v1"),
    ("phone_hub.team_delete", "phone_hub.v1"),
];

pub(super) fn operation_body_capability(operation: &str, body: &Value) -> Option<&'static str> {
    BODY_CAPABILITIES
        .iter()
        .find(|variant| variant.operations.contains(&operation) && (variant.applies)(body))
        .map(|variant| variant.capability)
        .or_else(|| operation_capability(operation))
}

pub(super) fn operation_capability(operation: &str) -> Option<&'static str> {
    OPERATION_CAPABILITIES
        .iter()
        .find(|(name, _)| *name == operation)
        .map(|(_, capability)| *capability)
}

/// Every capability a request from one of the app's windows can need. The
/// operations only the app itself sends (the phone hub's) go to the backend
/// on this computer, so they are left out.
pub(super) fn requestable_capabilities() -> impl Iterator<Item = &'static str> {
    OPERATION_CAPABILITIES
        .iter()
        .filter(|(operation, _)| !super::native_only(operation))
        .map(|(_, capability)| *capability)
        .chain(BODY_CAPABILITIES.iter().map(|variant| variant.capability))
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
            "schedule.show",
            "schedule.put",
            "schedule.delete",
            "schedule.run_once",
            "schedule.occurrences",
            "schedule.inspect",
        ] {
            assert_eq!(operation_capability(operation), Some(operation));
        }
        assert_eq!(operation_capability("schedule.force"), None);
    }
}
