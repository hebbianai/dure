// What the agent of a conversation is doing now (#2967), read where the app
// holds it: the one place the line under its last message reads the store.
import { useClockValue } from "@/components/spaces/useNowTick";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { type AgentNow, agentNow, workedFor } from "@/lib/work/agentNow";
import { useStore } from "@/store";

/** What one of this app's agents is doing now, read as its own mark reads
 * it, with its runtime; `null` for an agent the app doesn't run. */
export function useAppAgentNow(
	id: string | undefined,
	askedAtMs: number | undefined,
): AgentNow | undefined | null {
	const sessionId = useStore((state) =>
		id === undefined ? undefined : state.agents.find((agent) => agent.id === id)?.sessionId,
	);
	const activity = useStore((state) => (id === undefined ? undefined : state.agentActivity[id]));
	const resolved = useAgentAttention((state) => (id === undefined ? undefined : state.displayStates[id]));
	const runtime = useStore((state) =>
		sessionId === undefined ? undefined : state.sessionAgentRuntimeState[sessionId],
	);
	const activityAtMs = useStore((state) =>
		sessionId === undefined ? undefined : state.sessionActivity[sessionId]?.at,
	);
	const observed = useStore((state) =>
		sessionId === undefined
			? undefined
			: hasSessionAgentRuntimeObservation(
					state.sessionAgentRuntimeState[sessionId],
					state.sessionAgentRuntimeObservers[sessionId],
				),
	);
	if (sessionId === undefined) return null;
	return agentNow(presentedAgentDisplayState(resolved, activity), { runtime, observed, askedAtMs, activityAtMs });
}

/** An agent this app runs is read as `useAppAgentNow` reads it; one it
 * doesn't, as its workspace says. A person has no line. */
export function useAgentNow(
	principal: TeamPrincipal | undefined,
	askedAtMs: number | undefined,
): AgentNow | undefined {
	const here = useAppAgentNow(principal?.kind === "agent" ? principal.agentId : undefined, askedAtMs);
	if (principal?.kind !== "agent") return undefined;
	if (here !== null) return here;
	// A workspace that says nothing of it has not said it can't be reached.
	return principal.state === undefined ? undefined : agentNow(agentDisplayState(principal.state), { askedAtMs });
}

/** How long a working agent has worked, in whole minutes (`workedFor`), for
 * the line and the list's row alike. Read off the lists' shared clock: it
 * changes at most once a minute, and rests while the window isn't in front. */
export function useWorkedFor(sinceMs: number | undefined): string {
	const visible = useWorkspaceVisible();
	return useClockValue((nowMs) => workedFor(sinceMs, nowMs), sinceMs !== undefined && visible);
}
