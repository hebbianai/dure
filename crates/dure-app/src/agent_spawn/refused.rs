//! Whether a cloud start was refused before the cloud had its task (#4429).
use super::*;

/// Why the cloud didn't take this start's task, only when its journal proves
/// that the task never left Dure. What the start's agent did later, its removal
/// included, doesn't change it.
pub fn refused_cloud_start_v1(events: &[AgentSpawnJournalEventV1]) -> Option<&str> {
    let AgentSpawnJournalEventBodyV1::Planned { plan } = &events.first()?.body else {
        return None;
    };
    if !matches!(
        plan.request.worktree,
        AgentSpawnWorktreePolicyV1::Cloud { .. }
    ) {
        return None;
    }
    let mut refused = None;
    for event in events {
        match &event.body {
            AgentSpawnJournalEventBodyV1::StagePrepared { inputs, .. }
                if inputs.stage() == AgentSpawnStageV1::StructuredPromptDelivery =>
            {
                refused = None;
            }
            AgentSpawnJournalEventBodyV1::StageFailed {
                stage,
                error_code,
                may_have_written,
                ..
            } => {
                let kept = *stage != AgentSpawnStageV1::StructuredPromptDelivery
                    || *may_have_written == Some(false);
                refused = (kept && error_code.starts_with("cloud_")).then_some(error_code.as_str());
            }
            AgentSpawnJournalEventBodyV1::RetryAuthorized { .. }
            | AgentSpawnJournalEventBodyV1::Succeeded => refused = None,
            _ => {}
        }
    }
    refused
}
