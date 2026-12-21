import { useMemo, useSyncExternalStore } from "react";
import {
	conversationActivityAt,
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { agentRowActivityAt } from "@/lib/spaces/unopenedAgentPresentation";
import { type AppState, useStore } from "@/store";
import type { Agent } from "@/types";

/** When an agent was last active: its latest prompt or its provider
 * conversation's latest activity, the time its rows show
 * (`agentRowActivityAt`). */
function activityAt(
	agent: Agent,
	promptActivity: AppState["sessionActivity"][string] | undefined,
): number | undefined {
	return agentRowActivityAt(
		promptActivity,
		conversationActivityAt(agent.id, managedConversationId(agent)),
	);
}

/** A provider-reported activity time re-renders the reader. */
function useConversationPresentationRevision(): number {
	return useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
}

/** When each of these agents was last active, by its record: agents on two
 * backends can have one id, and each has its own sessions (#3259). An agent
 * whose activity was never seen has no entry. */
export function useAgentsActivityAt(
	agents: readonly Agent[],
): ReadonlyMap<Agent, number> {
	const sessionActivity = useStore((state) => state.sessionActivity);
	const presentationRevision = useConversationPresentationRevision();
	return useMemo(() => {
		const times = new Map<Agent, number>();
		for (const agent of agents) {
			const at = activityAt(agent, sessionActivity[agent.sessionId]);
			if (at !== undefined) times.set(agent, at);
		}
		return times;
	}, [agents, sessionActivity, presentationRevision]);
}
