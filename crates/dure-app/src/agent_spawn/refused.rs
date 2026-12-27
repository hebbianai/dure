//! Whether a cloud start was refused before the cloud had its task (#4429).
use super::*;

/// A cloud start whose journal proves that its task never left Dure.
#[derive(Debug, PartialEq, Eq)]
pub struct RefusedCloudStartV1<'a> {
    pub code: &'a str,
    /// How many messages the start itself gave its agent: one more can have
    /// brought the task to the cloud. None before the prompt's own stage.
    pub own_messages: i64,
}

/// Why the cloud didn't take this start's task, if the journal proves it. What
/// the start's agent did later, its removal included, doesn't change it.
pub fn refused_cloud_start_v1(
    events: &[AgentSpawnJournalEventV1],
) -> Option<RefusedCloudStartV1<'_>> {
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
                let prompt = *stage == AgentSpawnStageV1::StructuredPromptDelivery;
                let kept = !prompt || *may_have_written == Some(false);
                refused =
                    (kept && error_code.starts_with("cloud_")).then_some(RefusedCloudStartV1 {
                        code: error_code,
                        own_messages: i64::from(prompt),
                    });
            }
            AgentSpawnJournalEventBodyV1::RetryAuthorized { .. }
            | AgentSpawnJournalEventBodyV1::Succeeded => refused = None,
            _ => {}
        }
    }
    refused
}
