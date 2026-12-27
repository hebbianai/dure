import { conversationActivityAt } from "@/lib/agents/chat/conversationPresentationState";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { agentRowActivityAt } from "@/lib/spaces/unopenedAgentPresentation";
import type { AppState } from "@/store";
import type { Agent } from "@/types";

/** When an agent was last active: its latest prompt or its provider
 * conversation's latest activity, the time its rows show
 * (`agentRowActivityAt`). */
function agentActivityAt(
	agent: Agent,
	promptActivity: AppState["sessionActivity"][string] | undefined,
): number | undefined {
	return agentRowActivityAt(
		promptActivity,
		conversationActivityAt(agent.id, managedConversationId(agent)),
	);
}

/** When each of these agents was last active, by its record: agents on two
 * backends can have one id, and each has its own sessions (#3259). An agent
 * whose activity was never seen has no entry. Every surface that orders
 * agents by their activity reads it here, so the screen and the CLI order
 * alike. */
export function agentsActivityAt(
	agents: readonly Agent[],
	sessionActivity: AppState["sessionActivity"],
): ReadonlyMap<Agent, number> {
	const times = new Map<Agent, number>();
	for (const agent of agents) {
		const at = agentActivityAt(agent, sessionActivity[agent.sessionId]);
		if (at !== undefined) times.set(agent, at);
	}
	return times;
}
