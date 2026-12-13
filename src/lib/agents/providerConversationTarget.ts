import type { ProviderConversationDetailsTarget } from "@/lib/agents/providerConversationDiscovery";
import type { ConversationSource } from "@/lib/agents/providerConversationSources";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import type { Agent, Project } from "@/types";

export type ProviderConversationProjectLocation = Pick<
	Project,
	"kind" | "sshHostId"
>;

/** Stable exact identity shared by transcript caches and presentation joins. */
export function providerConversationTargetKey(
	target: ProviderConversationDetailsTarget,
): string {
	return JSON.stringify([
		target.provider,
		target.conversationId,
		target.executionLocation,
		target.executionLocation === "ssh" ? (target.hostId ?? "") : "local",
	]);
}

/** Where an agent's provider keeps its conversations, from durable location
 * facts, never runtime kind. */
export function providerConversationLocation(
	agent: Pick<Agent, "runtimeBinding">,
	project: ProviderConversationProjectLocation | undefined,
): ConversationSource | undefined {
	const source = agent.runtimeBinding?.source ?? project?.kind;
	if (source === "local") return { executionLocation: "local" };
	if (source !== "ssh") return undefined;
	const hostId = agent.runtimeBinding?.hostId ?? project?.sshHostId;
	return hostId ? { executionLocation: "ssh", hostId } : undefined;
}

/** The exact conversation an agent is on, and where it is kept. */
export function providerConversationTargetForAgent(
	agent: Agent,
	project: ProviderConversationProjectLocation | undefined,
): ProviderConversationDetailsTarget | undefined {
	const conversationId = managedConversationId(agent);
	if (!conversationId) return undefined;

	const location = providerConversationLocation(agent, project);
	return location && { provider: agent.provider, conversationId, ...location };
}
