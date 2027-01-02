/// Whether an operation only observes durable agent state and can therefore
/// complete across replacement of the process serving that state.
#[must_use]
pub fn is_durable_agent_observation(operation: &str) -> bool {
    matches!(
        operation,
        "agent_conversation.activity.subscribe"
            | "agent_conversation.inspect"
            | "agent_conversation.read"
            | "agent_conversation.read_provider_history"
            | "agent_conversation.subscribe"
            | "agent_goal.get"
            | "agent_lifecycle.get"
            | "agent_manager.changes.subscribe"
            | "agent_manager.links"
            | "agent_mute.changes.subscribe"
            | "agent_mute.list"
            | "agent_read.changes.subscribe"
            | "agent_read.marks"
            | "agent_recovery.pin.get"
            | "agent_recovery.read"
            | "agent_recovery.waits"
            | "agent_runtime.changes.subscribe"
            | "agent_runtime.inspect"
            | "agent_runtime.follow_checks.get"
            | "agent_runtime.inbox_wake_policy.get"
            | "agent_runtime.keep_awake.get"
            | "agent_runtime.projection.inspect"
            | "agent_runtime.resting.list"
            | "agent_runtime.at_rest.inspect"
            | "agent_runtime.conversation_account.inspect"
            | "agent_runtime.conversation.resolve.v1"
            | "agent_runtime.native_session.list"
            | "agent_runtime.native_session.resolve.v1"
            | "agent_runtime.repair_intent.inspect.v1"
            | "agent_runtime.stake.inspect.v1"
            | "agent_runtime.turn_model.list"
            | "agent_runtime.final_response.read"
            | "agent_scope.get"
            | "agent_scope.history"
            | "agent_spawn.child_result_policy.get"
            | "agent_spawn.queue.get"
            | "agent_spawn.queue.limit.get"
            | "agent_spawn.queue.list"
            | "agent_unfinished.changes.subscribe"
            | "agent_unfinished.list"
            | "commitment.list"
            | "commitment.show"
            | "resource_reservation.list"
            | "work_claim.list"
            | "work_claim.progress"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_durable_observations_without_admitting_mutations() {
        for operation in [
            "agent_conversation.activity.subscribe",
            "agent_conversation.inspect",
            "agent_conversation.read",
            "agent_conversation.read_provider_history",
            "agent_conversation.subscribe",
            "agent_goal.get",
            "agent_lifecycle.get",
            "agent_manager.changes.subscribe",
            "agent_manager.links",
            "agent_mute.changes.subscribe",
            "agent_mute.list",
            "agent_read.changes.subscribe",
            "agent_read.marks",
            "agent_recovery.waits",
            "agent_runtime.changes.subscribe",
            "agent_runtime.inspect",
            "agent_runtime.follow_checks.get",
            "agent_runtime.inbox_wake_policy.get",
            "agent_runtime.keep_awake.get",
            "agent_runtime.projection.inspect",
            "agent_runtime.resting.list",
            "agent_runtime.at_rest.inspect",
            "agent_runtime.conversation_account.inspect",
            "agent_runtime.conversation.resolve.v1",
            "agent_runtime.native_session.list",
            "agent_runtime.native_session.resolve.v1",
            "agent_runtime.repair_intent.inspect.v1",
            "agent_runtime.stake.inspect.v1",
            "agent_runtime.turn_model.list",
            "agent_runtime.final_response.read",
            "agent_scope.get",
            "agent_scope.history",
            "agent_spawn.child_result_policy.get",
            "agent_spawn.queue.get",
            "agent_spawn.queue.limit.get",
            "agent_spawn.queue.list",
            "agent_unfinished.changes.subscribe",
            "agent_unfinished.list",
            "commitment.list",
            "commitment.show",
            "resource_reservation.list",
            "work_claim.list",
            "work_claim.progress",
        ] {
            assert!(is_durable_agent_observation(operation), "{operation}");
        }
        for operation in [
            "agent_conversation.recover",
            "agent_conversation.start_turn",
            "agent_conversation.continue_turn",
            "agent_goal.put",
            "agent_lifecycle.put",
            "agent_manager.choose",
            "agent_mute.set",
            "agent_name.set",
            "agent_read.mark",
            "agent_runtime.follow_checks.set",
            "agent_runtime.transition",
            "provider_credential_profile.register",
            "agent_runtime.inbox_wake_policy.put",
            "agent_scope.put",
            "agent_spawn.child_result_policy.put",
            "agent_spawn.queue.enqueue",
            "agent_spawn.queue.limit.set",
            "agent_spawn.queue.remove",
            "agent_spawn.queue.reorder",
            "agent_spawn.queue.start_now",
            "agent_unfinished.dismiss",
            "commitment.add",
            "commitment.done",
            "commitment.move",
            "commitment.cancel",
            "resource_reservation.blackout_put",
            "resource_reservation.blackout_remove",
            "resource_reservation.precedence_remove",
            "resource_reservation.precedence_set",
            "resource_reservation.release",
            "resource_reservation.reserve",
            "work_claim.put",
            "work_claim.release",
        ] {
            assert!(!is_durable_agent_observation(operation), "{operation}");
        }
    }
}
