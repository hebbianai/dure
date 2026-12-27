// What the agent of a conversation is doing now (#2967), read where the app
// holds it: the one place the line under its last message reads the store.
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useAgentRecovery } from "@/components/agents/useAgentRowFacts";
import { agentIndexOf } from "@/components/agents/useAgentIndex";
import { useClockValue } from "@/components/spaces/useNowTick";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { type AgentDisplayState, presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { restingText } from "@/lib/agents/restingWords";
import { useBackendStart } from "@/lib/platform/previousBackend";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import type { TurnFailureRecovery } from "@/lib/agents/chat/turnFailureReason";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { t } from "@/lib/i18n";
import { type AgentNow, agentNow, type AgentStop, reportedError, workedFor } from "@/lib/work/agentNow";
import { useShallow } from "zustand/react/shallow";
import { useStore } from "@/store";

/** Whether an ended session of one of this app's agents may only rest. This
 * computer's backend ends the sessions of agents it puts to rest (#3928), and
 * until it is up it can't say which those are (#4418). */
function useExitUnsaid(id: string | undefined): boolean {
	const unsaid = useAgentAttention((facts) => id !== undefined && facts.recoveryUnknown[id] === true);
	return useAgentBackendStart(id) !== null && unsaid;
}

function useAgentBackendStart(id: string | undefined) {
	return useBackendStart(
		useStore((store) => {
			const agent = id === undefined ? undefined : agentIndexOf(store.agents).get(id);
			return agent && agentBackendProfileId(agent);
		}),
	);
}

/** The state a list marks one of this app's agents with: none while its
 * backend, still to come up, hasn't said it (#4418). */
export function useAgentMarkedState(id: string | undefined): AgentDisplayState | undefined {
	const state = useAgentShownState(id);
	const start = useAgentBackendStart(id);
	const unsaid = useExitUnsaid(id);
	const unread = unsaid || start === "starting" || start === "failed";
	return unread && state === "unknown" ? undefined : state;
}

/** The state of one of this app's agents, as its row shows it. */
export function useAgentShownState(id: string | undefined): AgentDisplayState | undefined {
	const state = useAgentAttention((facts) => (id === undefined ? undefined : facts.displayStates[id]));
	const unsaid = useExitUnsaid(id);
	return unsaid && state === "exited" ? "unknown" : state;
}

/** What one of this app's agents is doing now, read as its own mark reads
 * it, with its runtime; `null` for an agent the app doesn't run. */
export function useAppAgentNow(
	id: string | undefined,
	askedAtMs: number | undefined,
): AgentNow | undefined | null {
	const sessionId = useStore((state) =>
		id === undefined ? undefined : agentIndexOf(state.agents).get(id)?.sessionId,
	);
	const activity = useStore((state) => (id === undefined ? undefined : state.agentActivity[id]));
	const resolved = useAgentShownState(id);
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
	const error = useStore(
		useShallow((state) => {
			const agent = id === undefined ? undefined : agentIndexOf(state.agents).get(id);
			return agent && reportedError(agent, state);
		}),
	);
	const { restingSinceMs, ...recovery } = useAgentRecovery(id ?? "");
	const restsAfterFailure = useAgentAttention((facts) => id !== undefined && facts.restingAfterFailure[id] === true);
	if (sessionId === undefined) return null;
	return agentNow(presentedAgentDisplayState(resolved, activity), {
		runtime,
		observed,
		askedAtMs,
		activityAtMs,
		restingSinceMs,
		restsAfterFailure,
		error,
		recovery,
	});
}

/** Why an agent stopped, for its row and the line under its conversation
 * alike (#4550), when, where the words name no time of their own, and what
 * its person can do about it. */
export function stopWords(
	{ sinceMs, limitResetsAtMs, promptWaits }: AgentStop,
	nowMs = Date.now(),
): { text: string; atMs?: number; recoveries: readonly TurnFailureRecovery[] } {
	if (promptWaits) return { text: t("work.conversations.notRunningMessageWaits"), recoveries: [] };
	const limit =
		limitResetsAtMs !== undefined && limitResetsAtMs > nowMs
			? agentRecoveryText({ limitResetsAtMs }, nowMs)
			: undefined;
	if (limit) return { text: limit, recoveries: [] };
	return {
		text: t("agents.chat.lifecycle.turn_failed"),
		...(sinceMs === undefined ? {} : { atMs: sinceMs }),
		recoveries: ["go_on"],
	};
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

/** Last verified live-observed runtime activity timestamp for an agent this
 * app runs, used as a fallback age when no interim finding is available. */
export function useVerifiedAgentActivityAt(principal: TeamPrincipal | undefined): number | undefined {
	const id = principal?.kind === "agent" ? principal.agentId : undefined;
	return useStore((state) => {
		if (id === undefined) return undefined;
		const sessionId = agentIndexOf(state.agents).get(id)?.sessionId;
		if (sessionId === undefined) return undefined;
		const runtime = state.sessionAgentRuntimeState[sessionId];
		const observed = hasSessionAgentRuntimeObservation(
			runtime,
			state.sessionAgentRuntimeObservers[sessionId],
		);
		if (
			!observed ||
			runtime?.lifecycle !== "running" ||
			runtime.activity !== "working" ||
			runtime.progress?.progress_unconfirmed === true
		) {
			return undefined;
		}
		return state.sessionActivity[sessionId]?.at;
	});
}

/** How long a working agent has worked, in whole minutes (`workedFor`), for
 * the line and the list's row alike. Read off the lists' shared clock: it
 * changes at most once a minute, and rests while the window isn't in front. */
export function useWorkedFor(sinceMs: number | undefined): string {
	const visible = useWorkspaceVisible();
	return useClockValue((nowMs) => workedFor(sinceMs, nowMs), sinceMs !== undefined && visible);
}

/** What a list says of an agent that rests (`restingText`), off the same
 * clock; empty for one that doesn't. */
export function useRestingText(sinceMs: number | undefined): string {
	const visible = useWorkspaceVisible();
	return useClockValue(
		(nowMs) => (sinceMs === undefined ? "" : restingText(sinceMs, nowMs)),
		sinceMs !== undefined && visible,
	);
}

/** Current clock value shared with `useWorkedFor`, ticking only while active
 * and visible so quiet progress age updates without waking any model. */
export function useQuietProgressNowMs(active: boolean): number {
	const visible = useWorkspaceVisible();
	return useClockValue((nowMs) => nowMs, active && visible);
}
