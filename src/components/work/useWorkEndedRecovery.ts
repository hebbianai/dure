import { useEndedSessionRecovery } from "@/components/sessions/useEndedSessionRecovery";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import type { Agent } from "@/types";

/** The way on from an ended Agent in Work. The view shows the composer by
 * itself once it runs. */
export function useWorkEndedRecovery(agent: Agent, paneId: string | undefined) {
	const select = useWorkConversationStore((state) => state.select);
	const closeSide = useWorkSideStore((state) => state.close);
	const profile = agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
	return useEndedSessionRecovery(agent, {
		...(paneId ? { paneId } : {}),
		showAgent: (nextId) => select(agentKey(profile, nextId)),
		signIn: () => void revealAgent(agent.id),
		close: () => closeSide(agentKey(profile, agent.id)),
	});
}
