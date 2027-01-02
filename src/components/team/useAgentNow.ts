// What the agent of a conversation is doing now (#2967), read where the app
// holds it: the one place the line under its last message reads the store.
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useAgentRecovery } from "@/components/agents/useAgentRowFacts";
import { agentIndexOf, useIndexedAgent } from "@/components/agents/useAgentIndex";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useClockValue } from "@/components/spaces/useNowTick";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import { structuredAgentActivity } from "@/lib/agents/structuredAgentRuntime";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { type AgentDisplayState, presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { restingText } from "@/lib/agents/restingWords";
import { useBackendStart } from "@/lib/platform/previousBackend";
import { hasSessionAgentRuntimeObservation } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import { presentTurnFailure, type TurnFailureRecovery, turnFailureRowCopy } from "@/lib/agents/chat/turnFailureReason";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { t } from "@/lib/i18n";
import { type AgentNow, agentNow, type AgentStop, hostCompactingSince, reportedError, unlistedChatAgentNow, workedFor } from "@/lib/work/agentNow";
import { formatHeavyTurnWait } from "@/lib/work/heavyTurnWait";
import { useShallow } from "zustand/react/shallow";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** A Chat's line and its waiting messages read the same live session. */
export function useChatCompaction(binding: { agentId: string; interactionSessionId: string }) {
	const agent = useIndexedAgent(binding.agentId);
	const sinceMs = useAgentCompactingSince(agent, binding.interactionSessionId);
	const title = useAgentTitle(sinceMs === undefined ? undefined : agent);
	return sinceMs === undefined ? undefined : {
		sinceMs,
		caption: t("team.notDelivered.compacting", { agent: title || t("common.agent") }),
	};
}

/** The transcript and pane badge can show a compaction even between turns. */
export function useAgentCompactingSince(agent: Agent | undefined, interactionSessionId?: string) {
	return useStore((state) => {
		if (!agent) return undefined;
		const profile = agent.interactionProfile;
		if (profile?.kind === "structured_protocol") {
			if (interactionSessionId && profile.interactionSessionId !== interactionSessionId) return undefined;
			return structuredAgentActivity(agent, state.structuredAgentRuntimeTiers)?.compactingSinceUnixMs;
		}
		const runtime = state.sessionAgentRuntimeState[agent.sessionId];
		const observers = state.sessionAgentRuntimeObservers[agent.sessionId];
		return hostCompactingSince(runtime, hasSessionAgentRuntimeObservation(runtime, observers));
	});
}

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

function agentOnProfile(
	agents: readonly Agent[],
	id: string | undefined,
	profile: string | undefined,
): Agent | undefined {
	if (id === undefined) return undefined;
	const indexed = agentIndexOf(agents).get(id);
	if (profile === undefined || (indexed && agentBackendProfileId(indexed) === profile)) {
		return indexed;
	}
	return agents.find((candidate) => candidate.id === id && agentBackendProfileId(candidate) === profile);
}

/** One of this app's agents by id, optionally narrowed to a backend profile
 * so a namesake on another backend never masks an unlisted agent. */
export function useProfiledAgent(
	id: string | undefined,
	profile?: string,
): Agent | undefined {
	return useStore((state) => agentOnProfile(state.agents, id, profile));
}

/** What one of this app's agents is doing now, read as its own mark reads
 * it, with its runtime; `null` for an agent the app doesn't run. */
export function useAppAgentNow(
	id: string | undefined,
	askedAtMs: number | undefined,
	profile?: string,
): AgentNow | undefined | null {
	const agent = useStore((state) => agentOnProfile(state.agents, id, profile));
	// A Chat may still carry the session ID of its former terminal.
	const sessionId = agent?.interactionProfile?.kind === "structured_protocol" ? undefined : agent?.sessionId;
	const chat = useStore((state) => agent && structuredAgentActivity(agent, state.structuredAgentRuntimeTiers));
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
			const matched = agentOnProfile(state.agents, id, profile);
			return matched && reportedError(matched, state);
		}),
	);
	const { restingSinceMs, ...recovery } = useAgentRecovery(id ?? "");
	// A Chat's backend reports no error while it repairs a passing fault
	// (#4529), and lists the wait only while that failure is the latest.
	const cutOff = error ?? (agent?.interactionProfile && recovery.fault ? {} : undefined);
	const restsAfterFailure = useAgentAttention((facts) => (id === undefined ? undefined : facts.restingAfterFailure[id]));
	const heavyTurnWait = useAgentAttention((facts) => (id === undefined ? undefined : facts.heavyTurnWaits[id]));
	if (!agent) return null;
	return agentNow(presentedAgentDisplayState(resolved, activity), {
		runtime,
		observed,
		chat,
		askedAtMs,
		activityAtMs,
		restingSinceMs,
		restsAfterFailure,
		error: cutOff,
		recovery,
		heavyTurnWait,
	});
}

/** Why an agent stopped, for its row and the line under its conversation
 * alike (#4550), when, where the words name no time of their own, and what
 * its person can do about it. `row`: the reason in a few words, where the
 * sentence is long for a row. `atLimit`: its mark says that a limit stopped it. */
export function stopWords(
	{ sinceMs, limitResetsAtMs, promptWaits, reason, cause }: AgentStop,
	nowMs = Date.now(),
	atLimit = false,
): { text: string; row?: string; atMs?: number; atLimit?: true; recoveries: readonly TurnFailureRecovery[] } {
	if (promptWaits) return { text: t("work.conversations.notRunningMessageWaits"), recoveries: [] };
	const limit =
		limitResetsAtMs !== undefined && limitResetsAtMs > nowMs
			? agentRecoveryText({ limitResetsAtMs }, nowMs)
			: undefined;
	if (limit) return { text: limit, atLimit: true, recoveries: [] };
	const failure = reason && presentTurnFailure(reason, cause);
	// Going on at a limit only meets it again.
	const limited = atLimit || failure?.atLimit;
	return {
		text: t(failure?.copy ?? (limited ? "agents.status.limitReached" : "agents.chat.lifecycle.turn_failed")),
		...(reason && failure && { row: t(turnFailureRowCopy(reason, cause)) }),
		...(limited && { atLimit: true }),
		...(sinceMs === undefined ? {} : { atMs: sinceMs }),
		recoveries: limited ? [] : ["go_on"],
	};
}

/** Live backend chat activity for an agent listed in Work without an entry
 * in the app's own agent store. */
export function useUnlistedChatActivity(
	profile: string | undefined,
	agentId: string | undefined,
): DureAgentActivityV1 | undefined {
	return useStore((state) =>
		profile === undefined || agentId === undefined
			? undefined
			: state.structuredAgentRuntimeTiers[profile]?.[agentId],
	);
}

/** An agent this app runs is read as `useAppAgentNow` reads it; an unlisted
 * Chat agent is read from its backend's chat activity feed; any other, as its
 * workspace says. A person has no line. */
export function useAgentNow(
	principal: TeamPrincipal | undefined,
	askedAtMs: number | undefined,
	profile?: string,
	departed = false,
): AgentNow | undefined {
	const agentId = principal?.kind === "agent" ? principal.agentId : undefined;
	const here = useAppAgentNow(agentId, askedAtMs, profile);
	const unlisted = useUnlistedChatActivity(
		here === null && !departed ? profile : undefined,
		agentId,
	);
	if (principal?.kind !== "agent") return undefined;
	if (here !== null) return here;
	if (unlisted) return unlistedChatAgentNow(unlisted, askedAtMs);
	// A workspace that says nothing of it has not said it can't be reached.
	return principal.state === undefined ? undefined : agentNow(agentDisplayState(principal.state), { askedAtMs });
}

/** Last verified live-observed runtime activity timestamp for an agent this
 * app runs, used as a fallback age when no interim finding is available. */
export function useVerifiedAgentActivityAt(
	principal: TeamPrincipal | undefined,
	profile?: string,
): number | undefined {
	const id = principal?.kind === "agent" ? principal.agentId : undefined;
	return useStore((state) => {
		if (id === undefined) return undefined;
		const sessionId = agentOnProfile(state.agents, id, profile)?.sessionId;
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

/** One clock and one description for the Work row and the conversation. */
export function useResponseTiming(now: Extract<AgentNow, { kind: "responding" }> | undefined) {
	const time = useWorkedFor(now && !now.switchingAccount
		? now.compactingSinceMs ?? now.heavyTurnWait?.sinceMs ?? now.quietSinceMs ?? now.sinceMs
		: undefined);
	if (now?.heavyTurnWait) {
		return { time, wait: formatHeavyTurnWait(now.heavyTurnWait, time, {
			one: () => t("work.conversations.heavyTurnWaitOne"),
			other: (count) => t("work.conversations.heavyTurnWaitOther", { count }),
			elapsed: (elapsed) => t("work.conversations.heavyTurnWaitElapsed", { time: elapsed }),
		}) };
	}
	if (now?.quietSinceMs !== undefined) {
		const label = t("agents.progress.noOutput");
		return { time, wait: time ? `${label} · ${time}` : label, warning: t("agents.progress.noOutputDescription") };
	}
	return { time };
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
