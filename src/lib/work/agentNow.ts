// What the agent of a conversation is doing now, for the one line under its
// last message in the new Work screen (#2967). Read from the app's one
// display state and the runtime it already holds; nothing of its own.
import { shallow } from "zustand/shallow";
import type { ReportedTurnFailure } from "@/lib/agents/chat/turnFailureRecord";
import type { RecoveryFault } from "@/lib/agents/accountRecoveryContract";
import {
	type AgentDisplayState,
	hostTurnRuns,
	isFailedDisplayState,
	type RestingAfterFailure,
} from "@/lib/agents/agentStateModel";
import { type AgentRecoveryNote, agentRecoveryNote } from "@/lib/agents/agentRowModel";
import { currentLang } from "@/lib/i18n";
import { waitsForPerson } from "@/lib/agents/needsPerson";
import {
	readableProgramMessage,
	waitingProgramStatusNotice,
	workingProgramMessage,
} from "@/lib/agents/programStatus";
import type { TurnFailureCause, TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";
import {
	structuredActivityDisplayState,
	structuredAgentActivity,
	type StructuredAgentRuntimeTiers,
} from "@/lib/agents/structuredAgentRuntime";
import { workedForIn } from "@/lib/ui/compactDuration";
import type { HeavyTurnWait } from "@/lib/work/heavyTurnWait";
import type { Agent } from "@/types";

/** The error that an agent's Host, or a Chat's backend, reports of it. */
export interface AgentReportedError {
	/** When it began, where they say so: an older Host or backend doesn't. */
	sinceMs?: number;
	/** No turn failed: a Chat's message waits, and only a person can start its
	 * runtime again (`DureAgentActivityV1.wait`). */
	promptWaits?: true;
	/** Why its turn failed, where they know it, and what the provider reported
	 * of that. */
	reason?: TurnFailureReason;
	cause?: TurnFailureCause;
}

/** Why an agent stopped, as far as it is known. Without `promptWaits` its
 * last turn failed. */
export interface AgentStop extends AgentReportedError {
	/** Its account's limit stopped it and nothing continues it: when that
	 * limit resets. */
	limitResetsAtMs?: number;
}

export type AgentNow =
	/** It works, as its mark names it: what its program reports it is doing
	 * and since when it works, where the app knows them. `unconfirmed` while
	 * its Host has had no sign of activity for long: it may be stuck.
	 * `switchingAccount`: it connects because its backend moves it to another
	 * account. */
	| {
			kind: "responding";
			display: "working" | "connecting";
			reported?: string;
			sinceMs?: number;
			compactingSinceMs?: number;
			heavyTurnWait?: HeavyTurnWait;
			quietSinceMs?: number;
			unconfirmed?: true;
			switchingAccount?: true;
	  }
	/** It waits for its person: the wait as its mark names it, and the
	 * program's own words for it when they say something. `stop` only beside
	 * `error`. */
	| { kind: "waits"; display: AgentDisplayState; reported?: string; stop?: AgentStop }
	/** Its turn stopped at its account's limit, or a passing fault (`fault`)
	 * cut it off, and its backend continues it by itself then: no one needs to
	 * act. */
	| { kind: "continues"; atMs: number; fault?: RecoveryFault }
	/** Its session ended, or this window can't reach it: each as its mark
	 * names it, so one that can't be reached is never called ended. One that
	 * its backend lists as resting ended, and says since when it rests. */
	| { kind: "away"; display: "exited" | "unknown"; restingSinceMs?: number; restsAfterFailure?: RestingAfterFailure };

/** What the app holds of the agent. */
export interface AgentNowFacts {
	runtime?: Pick<HmuxAgentRuntimeState, "lifecycle" | "programStatus"> &
		Partial<Pick<HmuxAgentRuntimeState, "activity" | "backgroundWork" | "progress" | "compactingSinceUnixMs" | "quietSinceUnixMs">>;
	/** A Chat dates compaction and quiet time from the exact driver, independently of its timeline. */
	chat?: Pick<DureAgentActivityV1, "compactingSinceUnixMs" | "quietSinceUnixMs">;
	/** Whether a live stream supports `runtime`; without one its program's
	 * last report may be long over and its words are not repeated. */
	observed?: boolean;
	/** When the person's message it has yet to answer was sent. */
	askedAtMs?: number;
	/** Its session's activity time, as the store holds it (`sessionActivity`):
	 * for a session its Host runs, when this window saw its turn start or end
	 * (`hostTurnMoved`). A Chat's moves while its words arrive. */
	activityAtMs?: number;
	/** Since when its backend says that it rests (#3928). */
	restingSinceMs?: number;
	/** Its last turn had failed when it was put to rest (#4550); `"limit"` for a usage/rate limit. */
	restsAfterFailure?: boolean | "limit";
	/** The error reported of it now (`reportedError`). */
	error?: AgentReportedError;
	/** What its backend's recovery last reported for it. */
	recovery?: Pick<AgentRecoveryNote, "continuesAtMs" | "fault" | "limitResetsAtMs" | "switchingAccount">;
	/** Privacy-safe heavy-command turn wait (`dure turn`, #4860). */
	heavyTurnWait?: HeavyTurnWait;
}

/** The error reported by one backend chat activity reading. */
function chatReportedError(
	chat: DureAgentActivityV1 | undefined,
): AgentReportedError | undefined {
	if (chat?.attention !== "error") return undefined;
	return {
		...(chat.attentionSinceUnixMs !== undefined ? { sinceMs: chat.attentionSinceUnixMs } : {}),
		...(chat.wait ? { promptWaits: true } : chat.turnFailure),
	};
}

/** The error reported of `agent` now. A Chat's session id may still name the
 * terminal it was before, so only its backend speaks for it. */
export function reportedError(
	agent: Pick<Agent, "id" | "interactionProfile" | "sessionId">,
	state: {
		readonly sessionAgentRuntimeState: Readonly<Record<string, HmuxAgentRuntimeState | undefined>>;
		readonly structuredAgentRuntimeTiers: StructuredAgentRuntimeTiers;
	},
): AgentReportedError | undefined {
	if (agent.interactionProfile?.kind === "structured_protocol") {
		return chatReportedError(
			structuredAgentActivity(agent, state.structuredAgentRuntimeTiers),
		);
	}
	const source = state.sessionAgentRuntimeState[agent.sessionId];
	if (source?.attention !== "error") return undefined;
	const why =
		typeof source.turnFailure === "string" ? { reason: source.turnFailure } : source.turnFailure;
	return {
		...(source.attentionSinceUnixMs !== undefined ? { sinceMs: source.attentionSinceUnixMs } : {}),
		...why,
	};
}

/** What an unlisted Chat agent is doing now from its backend's chat activity
 * tier, when the app has no Agent record of its own for it. */
export function unlistedChatAgentNow(
	activity: DureAgentActivityV1,
	askedAtMs?: number,
): AgentNow | undefined {
	return agentNow(structuredActivityDisplayState(activity), {
		chat: activity,
		askedAtMs,
		error: chatReportedError(activity),
	});
}

/** Only the facts a catalog row can show. Repeated backend snapshots
 * must not rebuild the entire layout when those facts stayed the same. */
export function createReportedFailures() {
	let previous = new Map<string, ReportedTurnFailure>();
	return (agents: readonly Agent[], state: Parameters<typeof reportedError>[1]) => {
		const next = new Map<string, ReportedTurnFailure>();
		for (const agent of agents) {
			const failure = reportedError(agent, state);
			if (!failure?.reason) continue;
			const { reason, cause } = failure;
			const was = previous.get(agent.id);
			next.set(agent.id, was?.reason === reason && shallow(was.cause, cause) ? was : { reason, cause });
		}
		if (!shallow(previous, next)) previous = next;
		return previous;
	};
}

/** Since when a working agent works: the person's message it has yet to
 * answer, so their wait never starts over; once it wrote back and works on,
 * when this window saw its Host start the turn that runs. Only a turn its
 * Host shows running under a live stream is dated: a Chat's activity time
 * moves while its words arrive, and counts for nothing here. */
function workingSinceMs({ runtime, observed, askedAtMs, activityAtMs }: AgentNowFacts): number | undefined {
	if (askedAtMs !== undefined) return askedAtMs;
	return runtime !== undefined && observed !== false && runs(runtime) ? activityAtMs : undefined;
}

const runs = (runtime: NonNullable<AgentNowFacts["runtime"]>) =>
	runtime.lifecycle === "running" &&
	runtime.activity !== undefined &&
	hostTurnRuns({ activity: runtime.activity, backgroundWork: runtime.backgroundWork });

/** When the person's message the agent has yet to answer was sent: the
 * conversation's newest message, when it is theirs. The Chat counts from its
 * turn's message the same way. */
export function unansweredSinceMs(
	messages: readonly Pick<TeamMessage, "author" | "createdAtMs" | "threadRoot">[] | undefined,
	viewer: PrincipalId,
): number | undefined {
	for (let index = (messages?.length ?? 0) - 1; index >= 0; index -= 1) {
		const message = messages?.[index];
		if (message === undefined || message.threadRoot !== undefined) continue;
		return message.author === viewer ? message.createdAtMs : undefined;
	}
	return undefined;
}

/** How long a working agent has worked, for a list's row: the line's own
 * time without its seconds ("9 min", "1 hr 5 min" in English), and nothing in
 * its first minute. A row is read at a glance and its clock ticks twice a minute. */
export function workedFor(sinceMs: number | undefined, nowMs: number): string {
	return workedForIn(currentLang(), sinceMs, nowMs);
}

export function hostCompactingSince(runtime: AgentNowFacts["runtime"], observed: boolean | undefined) {
	return observed !== false && runtime?.lifecycle === "running" ? runtime.compactingSinceUnixMs : undefined;
}

/** At rest there is no line. */
export function agentNow(
	display: AgentDisplayState,
	facts: AgentNowFacts = {},
): AgentNow | undefined {
	const { runtime, observed, error, heavyTurnWait } = facts;
	const compactingSinceMs = facts.chat?.compactingSinceUnixMs ?? hostCompactingSince(runtime, observed);
	// A manual /compact can run at the prompt without opening a turn.
	if (display === "waiting" && compactingSinceMs !== undefined) {
		return { kind: "responding", display: "working", compactingSinceMs };
	}
	const recovery = agentRecoveryNote(facts.recovery ?? {}, display, false);
	if (display === "working" || display === "connecting") {
		const reported = workingProgramMessage(runtime, observed);
		const sinceMs = workingSinceMs(facts);
		const liveTurn = observed !== false && runtime && runs(runtime);
		const quietSinceMs = display === "working" && compactingSinceMs === undefined && !heavyTurnWait
			? facts.chat?.quietSinceUnixMs ?? (liveTurn ? runtime.quietSinceUnixMs : undefined)
			: undefined;
		const unconfirmed = liveTurn && runtime.progress?.progress_unconfirmed === true;
		return {
			kind: "responding",
			display,
			...(display === "working" && compactingSinceMs !== undefined && { compactingSinceMs }),
			...(display === "working" &&
				compactingSinceMs === undefined &&
				heavyTurnWait !== undefined && { heavyTurnWait }),
			...(reported ? { reported } : {}),
			...(sinceMs !== undefined ? { sinceMs } : {}),
			...(quietSinceMs !== undefined && { quietSinceMs }),
			...(unconfirmed && quietSinceMs === undefined && compactingSinceMs === undefined && heavyTurnWait === undefined
				? { unconfirmed: true }
				: {}),
			...(display === "connecting" && recovery.switchingAccount ? { switchingAccount: true } : {}),
		};
	}
	if (waitsForPerson(display)) {
		const message = waitingProgramStatusNotice(runtime, observed)?.message;
		const stop: AgentStop = {
			...error,
			...(recovery.limitResetsAtMs !== undefined ? { limitResetsAtMs: recovery.limitResetsAtMs } : {}),
		};
		return {
			kind: "waits",
			display,
			...(message && readableProgramMessage(message) ? { reported: message } : {}),
			...(isFailedDisplayState(display) && Object.keys(stop).length > 0 ? { stop } : {}),
		};
	}
	// An error that its backend continues by itself reads as waiting
	// (`recoveryAdjustedDisplayState`). A wait listed for one that finished
	// since is over.
	if (display === "waiting" && error && recovery.continuesAtMs !== undefined) {
		return { kind: "continues", atMs: recovery.continuesAtMs, ...(recovery.fault ? { fault: recovery.fault } : {}) };
	}
	if (
		display === "waiting" &&
		heavyTurnWait !== undefined &&
		recovery.continuesAtMs === undefined &&
		recovery.fault === undefined
	) {
		return { kind: "responding", display: "working", heavyTurnWait };
	}
	if (display === "exited" || display === "unknown") {
		const { restingSinceMs, restsAfterFailure } = facts;
		return restingSinceMs === undefined
			? { kind: "away", display }
			: {
					kind: "away",
					display: "exited",
					restingSinceMs,
					...(restsAfterFailure ? { restsAfterFailure } : {}),
				};
	}
	return undefined;
}
