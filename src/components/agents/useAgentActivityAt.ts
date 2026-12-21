import { useMemo, useSyncExternalStore } from "react";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { agentActivityTimes } from "@/lib/spaces/unopenedAgentPresentation";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** A provider-reported activity time re-renders the reader. */
function useConversationPresentationRevision(): number {
	return useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
}

/** When each of these agents was last active, by Agent id
 * (`agentActivityTimes`); an agent whose activity was never seen has no
 * entry. */
export function useAgentsActivityAt(
	agents: readonly Agent[],
): ReadonlyMap<string, number> {
	const sessionActivity = useStore((state) => state.sessionActivity);
	const presentationRevision = useConversationPresentationRevision();
	// A new provider-reported time is read through the revision.
	return useMemo(
		() => agentActivityTimes(agents, sessionActivity),
		[agents, sessionActivity, presentationRevision],
	);
}
