import { useEndedSessionRecovery } from "@/components/sessions/useEndedSessionRecovery";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import type { Agent } from "@/types";

/** The way on from an ended Agent in a Work column. The column shows the
 * composer by itself once it runs. */
export function useWorkEndedRecovery(agent: Agent, paneId: string | undefined) {
	const select = useWorkViewStore((state) => state.select);
	const closeColumn = useWorkViewStore((state) => state.closeColumn);
	return useEndedSessionRecovery(agent, {
		...(paneId ? { paneId } : {}),
		showAgent: select,
		signIn: () => void revealAgent(agent.id),
		close: () => closeColumn(agent.id),
	});
}
