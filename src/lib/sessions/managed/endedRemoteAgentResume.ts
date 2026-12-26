import { startStoppedAgentRuntime } from "@/lib/agents/agentRuntimeStart";
import { wakeClosedManagedLineage } from "@/lib/sessions/managed/managedClosedLineageWake";
import { useStore } from "@/store";

/** Resumes `conversationId` for an SSH Agent whose session ended, on the same
 * Host, folder and account (#4047). A backend that placed the Agent brings it
 * back, so that its records and the pane name one session; any other gets a
 * session of its own from here. Resolves false, and does nothing, for any
 * other Agent. */
export async function resumeEndedRemoteAgent(
	agentId: string,
	panelId: string,
	conversationId: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	const binding = agent?.runtimeBinding;
	const exact = conversationId.trim();
	if (
		!agent ||
		!exact ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "ssh"
	) {
		return false;
	}
	const {
		appKeepsRemoteSession,
		requireRemoteSessionEnded,
		startEndedRemoteAgent,
	} = await import("@/lib/sessions/launch/managedAgentFirstStart");
	if (binding.backendProfileId) {
		// Hibernate, which ends what a wake replaces, never asks whether the
		// session still runs, so the Host is asked first.
		await requireRemoteSessionEnded(binding);
		return (
			(await startStoppedAgentRuntime(agentId, binding.backendProfileId)) ||
			(await wakeClosedManagedLineage(agentId, exact, binding.sessionId)) !==
				undefined
		);
	}
	if (!appKeepsRemoteSession(agent)) return false;
	await startEndedRemoteAgent(agentId, panelId, exact);
	return true;
}
