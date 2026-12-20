// What the agent of a conversation is doing now (#2967), read where the app
// holds it: the one place the line under its last message reads the store.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { type AgentNow, agentNow } from "@/lib/work/agentNow";
import { useStore } from "@/store";

/** An agent this app runs is read as its own mark reads it, with its
 * runtime; one it doesn't, as its workspace says. A person has no line. */
export function useAgentNow(
	principal: TeamPrincipal | undefined,
	askedAtMs: number | undefined,
): AgentNow | undefined {
	const id = principal?.kind === "agent" ? principal.agentId : undefined;
	const sessionId = useStore((state) =>
		id === undefined ? undefined : state.agents.find((agent) => agent.id === id)?.sessionId,
	);
	const activity = useStore((state) => (id === undefined ? undefined : state.agentActivity[id]));
	const resolved = useAgentAttention((state) => (id === undefined ? undefined : state.displayStates[id]));
	const runtime = useStore((state) =>
		sessionId === undefined ? undefined : state.sessionAgentRuntimeState[sessionId],
	);
	const observed = useStore((state) =>
		sessionId === undefined
			? undefined
			: hasSessionAgentRuntimeObservation(
					state.sessionAgentRuntimeState[sessionId],
					state.sessionAgentRuntimeObservers[sessionId],
				),
	);
	if (principal?.kind !== "agent") return undefined;
	if (sessionId === undefined) {
		// A workspace that says nothing of it has not said it can't be reached.
		return principal.state === undefined
			? undefined
			: agentNow(agentDisplayState(principal.state), { askedAtMs });
	}
	return agentNow(presentedAgentDisplayState(resolved, activity), { runtime, observed, askedAtMs });
}
