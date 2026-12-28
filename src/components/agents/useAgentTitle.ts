import { useSyncExternalStore } from "react";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	conversationTitle,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The Agent's title from the one title authority (`agentTitle`), as the
 * pane header and the rows name it, for a window that names one Agent.
 * Provider conversation titles live outside the store, so a new one
 * re-renders it too. */
export function useAgentTitle(agent: Agent | undefined): string | undefined {
	// Activity and titles of other agents must not redraw a transcript.
	const title = () => conversationTitle(agent?.id);
	useSyncExternalStore(subscribeConversationPresentation, title, title);
	return useStore((state) => (agent ? agentTitle(agent, state) : undefined));
}
