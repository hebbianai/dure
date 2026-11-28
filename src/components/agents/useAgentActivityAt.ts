import { useMemo, useSyncExternalStore } from "react";
import {
	conversationActivityAt,
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { agentRowActivityAt } from "@/lib/spaces/unopenedAgentPresentation";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** When an agent was last active: its latest prompt or its provider
 * conversation's latest activity, the time its rows show
 * (`agentRowActivityAt`). */
export function useAgentActivityAt(agent: Agent): number | undefined {
	const promptActivity = useStore(
		(state) => state.sessionActivity[agent.sessionId],
	);
	// A provider-reported activity time re-renders the reader.
	const presentationRevision = useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	return useMemo(
		() =>
			agentRowActivityAt(
				promptActivity,
				conversationActivityAt(agent.id, managedConversationId(agent)),
			),
		[agent, promptActivity, presentationRevision],
	);
}
