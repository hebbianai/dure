import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import {
	conversationRegistrationPeers,
	runningConversationPeers,
} from "@/lib/sessions/recovery/conversationRegistrationPeers";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The other running Agents that hold this Agent's conversation. Registrations
 * are compared only when the Agent list changes; the more frequent runtime
 * observations filter that result, which is almost always empty. */
export function useRunningConversationPeers(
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
