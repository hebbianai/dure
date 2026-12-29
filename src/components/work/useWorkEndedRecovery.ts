import { useEndedSessionRecovery } from "@/components/sessions/useEndedSessionRecovery";
import { useWorkAgentSignIn } from "@/components/work/useWorkAgentSignIn";
import { useWorkNeedsSignIn } from "@/components/work/useWorkNeedsSignIn";
import { resumeFromWork } from "@/components/work/useWorkResume";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { openConversationInWorkImporter } from "@/lib/sessions/sessionsPaneTarget";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { writesToWorkTerminal } from "@/lib/work/writeWorkTerminal";
import type { Agent } from "@/types";

/** The way on from an ended Agent in Work. The view shows the composer by
 * itself once it runs. Its sign-in runs beside the conversation, or in its
 * pane where Work can't. */
export function useWorkEndedRecovery(agent: Agent, paneId: string | undefined) {
	const select = useWorkConversationStore((state) => state.select);
	const closeSide = useWorkSideStore((state) => state.close);
	const profile = agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE;
	const signIn = useWorkAgentSignIn(agent);
	const { signIn: signInRequired } = useWorkNeedsSignIn(agent);
	const { recovery } = useEndedSessionRecovery(agent, {
		...(paneId ? { paneId } : {}),
		showAgent: (nextId) => select(agentKey(profile, nextId)),
		signIn: () => void (signIn ? signIn.open() : revealAgent(agent.id)),
		openHeldConversation: (target) =>
			void openConversationInWorkImporter(target),
		close: () => closeSide(agentKey(profile, agent.id)),
	});
	if (!writesToWorkTerminal(agent)) return { recovery, signInRequired };
	const resume = () => resumeFromWork(agent, paneId);
	return {
		recovery: {
			...recovery,
			resume,
			...(recovery.startSession && agent.started && managedConversationId(agent)
				? { startSession: async () => {
					await resume();
					return true;
				} }
				: {}),
		},
		signInRequired,
	};
}
