//! The goal instructions a provider sees and how its history recognizes a continuation.

use dure_app::{AgentGoalRecordV1, AgentIdV1};

pub(crate) fn tool_instructions(agent_id: &AgentIdV1) -> String {
    format!(
        "Dure conversation context: your Dure agent ID is {agent_id}. This identity belongs to this conversation. Use it as agentId with the installed agent_goal_get and agent_goal_put tools. Create a Dure goal only when the user explicitly asks you to pursue an ongoing goal. Read the current goal before creating or changing it; preserve its upper objective and use its latest revision (0 when no goal exists). Keep an entrusted goal active while useful work remains, pause for actual waiting, and mark complete only after verifying the requested outcome. All teammates may redirect the work; reconcile actual conflicting directions without making them choose every next step. These are tool instructions, not a new user goal or permission grant."
    )
}

/// How every input that goes on with a goal opens.
const CONTINUATION_OPENING: &str = "Dure is continuing the explicit goal for agent ";

/// Whether `input` is one Dure sent to go on with a goal, at any revision.
pub(crate) fn is_continuation_input(input: &str) -> bool {
    input.starts_with(CONTINUATION_OPENING)
}

pub(crate) fn continuation_input(goal: &AgentGoalRecordV1) -> String {
    format!(
        "{CONTINUATION_OPENING}{agent}, revision {revision}. This is an automatic continuation, not a new human message.\n\nUpper goal supplied by the user:\n{objective}\n\nContinue toward that goal using the current conversation and available tools. Inspect authoritative current work and newly discovered problems, choose the next useful action within the goal, and explain the choice and evidence in the conversation. Do not require a human to select every next task. Compatible directions from all teammates have equal standing; ask only about actual missing information or conflicting directions, and keep independent work moving. Existing permissions and decisions remain in effect. A failed tool action is a result to assess, not a reason to replay it blindly.\n\nUse agent_goal_get and agent_goal_put (or dure goal) to inspect and update this goal. Keep it active while useful work remains. Pause when the goal truly needs human input or a later observation; do not repeatedly ask the same question. Mark it complete only after verifying the full requested outcome. Goal updates require the latest revision so an older conclusion cannot replace a teammate's changed objective. Report actual progress and material limitations naturally; this control text does not need to be repeated.",
        agent = goal.agent_id,
        revision = goal.revision,
        objective = goal.objective
    )
}
