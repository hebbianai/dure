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

pub(super) fn operation_capability(operation: &str) -> Option<&'static str> {
    match operation {
        "agent_runtime.native.read" => Some("agent_runtime.native.read"),
        "agent_runtime.native.input" => Some("agent_runtime.native.input"),
        "agent_runtime.native.answer" => Some("agent_runtime.native.answer"),
        "backend.scope" => Some("backend.scope.v1"),
        "backend.release" => Some("backend.release.v1"),
        "workspace_environment.invoke" => Some("workspace_environment.v1"),
        "agent_goal.get" | "agent_goal.put" => Some("agent_goal.v1"),
        "agent_manager.links" | "agent_manager.choose" => Some("agent_manager.v1"),
        "provider_recovery.get"
        | "provider_recovery.put"
        | "provider_recovery.observe_usage"
        | "agent_recovery.read" => Some("account_recovery.v1"),
        "agent_recovery.waits" => Some("account_recovery.waits.v1"),
        "agent_recovery.pin.get" | "agent_recovery.pin.put" => {
            Some("account_recovery.boundary.v1")
        }
        "browser.resource" => Some("browser.resource.v1"),
        "slack.connector" => Some("slack.connector.v1"),
        "agent_conversation.answer_pending" => Some("agent_conversation.answer_pending"),
        "agent_conversation.inspect" => Some("agent_conversation.inspect"),
        "agent_conversation.interrupt_turn" => Some("agent_conversation.interrupt_turn"),
        "agent_conversation.read" => Some("agent_conversation.read.v7"),
        "agent_conversation.read_provider_history" => {
            Some("agent_conversation.read_provider_history")
        }
        "agent_conversation.read_queue" => Some("agent_conversation.read_queue"),
        "agent_conversation.inspect_input" => Some("agent_conversation.inspect_input"),
        "agent_conversation.recover" => Some("agent_conversation.recover"),
        "agent_conversation.start_turn" => Some("agent_conversation.start_turn"),
        "agent_conversation.continue_turn" => Some("agent_conversation.continue_turn"),
        "agent_conversation.enqueue_turn" => Some("agent_conversation.enqueue_turn"),
        "agent_conversation.cancel_queued_turn" => Some("agent_conversation.cancel_queued_turn"),
        "agent_conversation.steer_turn" => Some("agent_conversation.steer_turn"),
        "agent_spawn.apply" => Some("agent_spawn.apply"),
        "agent_spawn.preview" => Some("agent_spawn.preview.v2"),
        "agent_spawn.list" => Some("agent_spawn.list"),
        "agent_spawn.parents" => Some("agent_spawn.parents.v1"),
        "agent_spawn.status" => Some("agent_spawn.status"),
        "agent_runtime.inspect" => Some("agent_runtime.inspect"),
        "agent_runtime.native_rehost.reconcile" => Some("agent_runtime.native_rehost.reconcile"),
        "agent_runtime.native_resume.publish" => Some("agent_runtime.native_resume.publish"),
        // A backend that predates the question refuses it, and a launch then
        // starts without the answer.
        "agent_runtime.projection.inspect" | "agent_runtime.conversation_account.inspect" => {
            Some("agent_runtime.projection.inspect")
        }
        "agent_runtime.repair" => Some("agent_runtime.repair"),
        "agent_runtime.repair_intent.inspect.v1" => Some("agent_runtime.repair_intent.inspect.v1"),
        "agent_runtime.stop" => Some("agent_runtime.stop"),
        "agent_runtime.remove" => Some("agent_runtime.remove"),
        "agent_runtime.project_move.preview.v1" => Some("agent_runtime.project_move.preview.v1"),
        "agent_runtime.project_move.apply.v1" => Some("agent_runtime.project_move.apply.v1"),
        "agent_runtime.transition" => Some("agent_runtime.transition"),
        "agent_runtime.hibernate" => Some("agent_runtime.hibernate"),
        "agent_runtime.wake" => Some("agent_runtime.wake"),
        "agent_runtime.idle.inspect" => Some("agent_runtime.idle.inspect"),
        "agent_checkpoint.binding.ensure" => Some("agent_checkpoint.binding.ensure"),
        "client_view.authority.read" => Some("client_view.authority.read"),
        "client_view.generation.advance" => Some("client_view.generation.advance"),
        "client_view.read" => Some("client_view.read"),
        "client_view.write" => Some("client_view.write"),
        "dispatch.stop.apply" => Some("dispatch.stop.apply"),
        "dispatch.stop.preview" => Some("dispatch.stop.preview"),
        "dispatch.stop.status" => Some("dispatch.stop.status"),
        "orchestration.invoke" => Some("orchestration.invoke"),
        "projects.list" => Some("projects.list"),
        "projects.register" => Some("projects.register"),
        "projects.show" => Some("projects.show"),
        "provider_catalog.read" => Some("provider_catalog.read"),
        "provider_launch_defaults.get" => Some("provider_launch_defaults.get"),
        "provider_launch_defaults.put" => Some("provider_launch_defaults.put"),
        // A backend that predates the selection record refuses the operation,
        // which costs only Runs started while the app is closed.
        "provider_credential_profile.register" | "provider_credential_profile.select" => {
            Some("provider_credential_profile.register")
        }
        "schedule.list" => Some("schedule.list"),
        "schedule.show" => Some("schedule.show"),
        "schedule.put" => Some("schedule.put"),
        "schedule.delete" => Some("schedule.delete"),
        "schedule.run_once" => Some("schedule.run_once"),
        "schedule.occurrences" => Some("schedule.occurrences"),
        "schedule.inspect" => Some("schedule.inspect"),
        "workflow.delegate_once" => Some("workflow.delegate_once"),
        "workflow.delegate_once.complete" => Some("workflow.delegate_once.complete"),
        "workflow.delegate_once.show" => Some("workflow.delegate_once.show"),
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
