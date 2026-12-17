import { useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import { conversationContinuationName } from "@/lib/sessions/recovery/conversationContinuationName";
import {
	conversationRegistrationPeers,
	runningConversationPeers,
} from "@/lib/sessions/recovery/conversationRegistrationPeers";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** A running Agent that holds an agent's conversation, with the name every
 * line about it gives it. */
export interface RunningConversationPeer {
	readonly agentId: string;
	readonly name: string;
}

const NO_NAMES: readonly string[] = [];

/** The other running Agents that hold this Agent's conversation. Registrations
 * are compared only when the Agent list changes; the more frequent runtime
 * observations filter that result, which is almost always empty. */
function useRunningConversationPeerAgents(
	agentId: string | undefined,
): readonly Agent[] {
	const select = useMemo(() => {
		let agents: readonly Agent[] = [];
		let registered: readonly Agent[] = [];
		return (state: ReturnType<typeof useStore.getState>) => {
			if (state.agents !== agents) {
				agents = state.agents;
				registered = agentId
					? conversationRegistrationPeers(agents, agentId)
					: [];
			}
			return runningConversationPeers(registered, state);
		};
	}, [agentId]);
	return useStore(useShallow(select));
}

/** The other running Agents that hold `agent`'s conversation, each named as
 * the Work view, the pane, its menu and its recovery bar all say it: by the
 * title its row shows (`agentTitle`), or as another Agent with the same name
 * when that is `agent`'s own title. Provider conversation titles live outside
 * the store, so a new one re-renders it too. */
export function useRunningConversationPeers(
	agent: Agent | undefined,
): readonly RunningConversationPeer[] {
	const peers = useRunningConversationPeerAgents(agent?.id);
	useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const names = useStore(
		useShallow((state) => {
			if (!agent || peers.length === 0) return NO_NAMES;
			const ownTitle = agentTitle(agent, state);
			return peers.map((peer) =>
				conversationContinuationName(ownTitle, agentTitle(peer, state)),
			);
		}),
	);
	return useMemo(
		() => peers.map((peer, at) => ({ agentId: peer.id, name: names[at] })),
		[peers, names],
	);
}
