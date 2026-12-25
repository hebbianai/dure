import { managedAgentAwaitsFirstStart } from "@/lib/sessions/launch/managedAgentFirstStart";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import type { Agent, Project } from "@/types";

/** The Chat an Agent runs as, when it runs as one: its conversation has no
 * terminal session. What Resume is offered for and what Resume runs read it
 * here (#3631). */
export function chatProfileOf(agent: Agent): Agent["interactionProfile"] {
	return agent.runtimeBinding === undefined
		? agent.interactionProfile
		: undefined;
}

/** Whether an ended Agent still has the facts required to resume or start it:
 * its registered project still exists (when it belongs to one), and it holds
 * either a Chat interaction profile, an SSH managed binding awaiting its first
 * start, or a local managed runtime binding with both a recorded provider
 * conversation and a checkout path. */
export function canResumeEndedAgent(
	agent: Agent,
	projects: readonly Pick<Project, "id">[],
): boolean {
	if (
		agent.projectId &&
		!projects.some((project) => project.id === agent.projectId)
	) {
		return false;
	}
	if (chatProfileOf(agent)) {
		return true;
	}
	if (managedAgentAwaitsFirstStart(agent)) {
		return true;
	}
	if (
		agent.runtimeBinding?.runtime !== "hmux_managed_v1" ||
		agent.runtimeBinding.source !== "local"
	) {
		return false;
	}
	return Boolean(managedConversationId(agent) && agent.worktreePath.trim());
}
