import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { useStore } from "@/store";

/** Starts the ended session of an SSH Agent again, on the same Host, folder and
 * account (#4047): `conversationId`, or a new conversation for an Agent that
 * has none. A backend that placed the Agent starts it, so that its records and
 * the pane name one session; any other gets a session of its own from here.
 * Resolves false, and does nothing, for any other Agent. */
export async function resumeEndedRemoteAgent(
	agentId: string,
	panelId: string,
	conversationId?: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	const binding = agent?.runtimeBinding;
	if (
		!agent ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "ssh"
	) {
		return false;
	}
	const exact = conversationId?.trim();
	// Start fresh names none, and an Agent that has one resumes it instead.
	const known = managedConversationId(agent) || agent.conversationId?.trim();
	if (conversationId === undefined ? known : !exact) return false;
	if (binding.backendProfileId) {
		const { startEndedAgentRuntime } = await import(
			"@/lib/agents/agentRuntimeStart"
		);
		await startEndedAgentRuntime(
			agentId,
			binding.backendProfileId,
			binding.sessionId,
			exact,
		);
		return true;
	}
	const { appKeepsRemoteSession, startEndedRemoteAgent } = await import(
		"@/lib/sessions/launch/managedAgentFirstStart"
	);
	if (!appKeepsRemoteSession(agent)) return false;
	await startEndedRemoteAgent(agentId, panelId, exact);
	return true;
}
