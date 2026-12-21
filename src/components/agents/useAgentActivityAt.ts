import { useMemo, useSyncExternalStore } from "react";
import { agentsActivityAt } from "@/lib/agents/agentActivityTimes";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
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

/** When each of these agents was last active, by Agent id; an agent whose
 * activity was never seen has no entry. */
export function useAgentsActivityAt(
	agents: readonly Agent[],
): ReadonlyMap<string, number> {
	const sessionActivity = useStore((state) => state.sessionActivity);
	const presentationRevision = useConversationPresentationRevision();
	// A provider-reported time lives outside the store: its revision says
	// when to read again.
	return useMemo(
		() => agentsActivityAt(agents, sessionActivity),
		[agents, sessionActivity, presentationRevision],
	);
}
