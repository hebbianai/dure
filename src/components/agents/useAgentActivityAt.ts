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

export function useAgentActivityAt(agent: Agent): number | undefined {
	const promptActivity = useStore(
		(state) => state.sessionActivity[agent.sessionId],
	);
	const presentationRevision = useConversationPresentationRevision();
	return useMemo(
		() => activityAt(agent, promptActivity),
		[agent, promptActivity, presentationRevision],
	);
}

/** When each of these agents was last active, by Agent id; an agent whose
 * activity was never seen has no entry. */
export function useAgentsActivityAt(
	agents: readonly Agent[],
): ReadonlyMap<string, number> {
	const sessionActivity = useStore((state) => state.sessionActivity);
	const presentationRevision = useConversationPresentationRevision();
	return useMemo(() => {
		const times = new Map<string, number>();
		for (const agent of agents) {
			const at = activityAt(agent, sessionActivity[agent.sessionId]);
			if (at !== undefined) times.set(agent.id, at);
		}
		return times;
	}, [agents, sessionActivity, presentationRevision]);
}
