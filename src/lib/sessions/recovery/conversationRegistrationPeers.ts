import { hasPositiveAgentRuntimeObservation } from "@/lib/agents/agentRuntimeLiveness";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import type { Agent } from "@/types";

/** The backend of an Agent on this computer. One the app launched itself
 * records none: it is the app's own. */
function localBackendProfileId(agent: Agent): string {
	const binding = agent.runtimeBinding;
	return (
		(binding?.runtime === "hmux_managed_v1"
			? binding.backendProfileId
			: undefined) ??
		agent.canonicalSpawn?.backendProfileId ??
		"local"
	);
}

/** Saved references are review candidates, not proof of concurrent writers or
 * shared provider history directories. Hmux still owns runtime admission. */
export function conversationRegistrationPeers(
	agents: readonly Agent[],
	agentId: string,
): readonly Agent[] {
	const agent = agents.find((candidate) => candidate.id === agentId);
	const binding = agent?.runtimeBinding;
	if (
		!agent ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "local" ||
		agent.interactionProfile?.kind === "structured_protocol"
	)
		return [];
	const conversationId = managedConversationId(agent);
	if (!conversationId) return [];
	const backendProfileId = localBackendProfileId(agent);
	return agents.filter((candidate) => {
		const other = candidate.runtimeBinding;
		return (
			candidate.id !== agent.id &&
			candidate.provider === agent.provider &&
			candidate.interactionProfile?.kind !== "structured_protocol" &&
			other?.runtime === "hmux_managed_v1" &&
			other.source === "local" &&
			localBackendProfileId(candidate) === backendProfileId &&
			(other.workspaceId !== binding.workspaceId ||
				other.sessionId !== binding.sessionId) &&
			managedConversationId(candidate) === conversationId
		);
	});
}

type RuntimeObservations = Omit<
	Parameters<typeof hasPositiveAgentRuntimeObservation>[0],
	"agent"
>;

/** The registration peers observed running. An Agent that exited, was closed
 * or has not been observed since a reload only remembers the conversation:
 * nothing else is writing it, so there is nothing to review. */
export function runningConversationPeers(
	peers: readonly Agent[],
	observations: RuntimeObservations,
): readonly Agent[] {
	return peers.filter(
		(agent) =>
			observations.agentActivity[agent.id] !== "exited" &&
			hasPositiveAgentRuntimeObservation({ agent, ...observations }),
	);
}
