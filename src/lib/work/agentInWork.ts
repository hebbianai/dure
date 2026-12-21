// One of the app's agents in Work: its row, its conversation with the
// person, and whether Work answers what it asks, so an alert about it and the
// in-app list open the same place (#3113).
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { agentKey, directOfAgent } from "@/lib/work/conversationList";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** The key of the row of one of the app's agents. */
export function workRowKeyOf(agent: Agent): string {
	return agentKey(agentBackendProfileId(agent), agent.id);
}

/**
 * Whether Work opens the agent, rather than its pane: what it asks shows in
 * Work with a card that takes the answer, or it asks nothing. A Chat
 * Agent's cards answer there as in its Chat. A terminal agent opens its pane
 * while it waits on what only its terminal answers: a request whose card
 * leads to the terminal, or a wait no card shows, such as a trust prompt or
 * a sign-in.
 */
export function workOpensAgent(agent: Agent, runtime: HmuxAgentRuntimeState | undefined): boolean {
	const target = agentSessionWindowTarget(agent);
	if (target?.kind === "chat") return true;
	if (!target) return false;
	const requests = nativeAgentRequests(runtime, undefined);
	if (requests.answersHere) return true;
	return !requests.answersInTerminal && (runtime?.attention ?? "none") === "none";
}

/** Where the person's conversation with the agent is kept, once the list
 * read it and its backend's workspace: none before. */
export function agentWorkPlace(
	agent: Agent,
	{
		rows,
		organizationOf,
	}: {
		rows: readonly DirectConversation[];
		organizationOf: (profile: string) => string | undefined;
	},
): WorkConversationPlace | undefined {
	const profile = agentBackendProfileId(agent);
	const direct = directOfAgent(rows, profile, agent.id);
	const organization = organizationOf(profile);
	return direct && organization ? { organization, conversation: direct.conversation } : undefined;
}
