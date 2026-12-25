import { useStore } from "@/store";

/** Resumes `conversationId` for an SSH Agent whose session only this app
 * keeps, in a session of its own on the same Host, folder and account (#4047).
 * Resolves false, and does nothing, for any other Agent. */
export async function resumeEndedRemoteAgent(
	agentId: string,
	panelId: string,
	conversationId: string,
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
	const exact = conversationId.trim();
	const { appKeepsRemoteSession, startEndedRemoteAgent } = await import(
		"@/lib/sessions/launch/managedAgentFirstStart"
	);
	if (!exact || !appKeepsRemoteSession(agent)) return false;
	await startEndedRemoteAgent(agentId, panelId, exact);
	return true;
}
