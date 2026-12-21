import { isAgentPinned } from "@/lib/agents/agentPin";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { workIdentity } from "@/lib/work/workIdentity";
import { useStore } from "@/store";

/** Whether the person pinned the row's agent (#2651); undefined for a
 * conversation that names no agent, which has nothing to pin. */
export function useWorkRowPinned(row: WorkConversationRow): boolean | undefined {
	const { profile, agentId } = workIdentity(row);
	return useStore((state) => (profile && agentId ? isAgentPinned(state.pinnedPanes, profile, agentId) : undefined));
}

/** Pins the row's agent, last among the pinned ones, or unpins it. */
export function pinWorkRow(row: WorkConversationRow, pinned: boolean): void {
	const { profile, agentId } = workIdentity(row);
	if (profile && agentId) useStore.getState().setAgentPinned(profile, agentId, pinned);
}
