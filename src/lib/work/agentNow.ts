// What the agent of a conversation is doing now, for the one line under its
// last message in the new Work screen (#2967). Read from the app's one
// display state and the runtime it already holds; nothing of its own.
import { type AgentDisplayState, hostTurnRuns } from "@/lib/agents/agentStateModel";
import { formatWorkedDuration } from "@/lib/agents/chat/chatFormat";
import { waitsForPerson } from "@/lib/agents/needsPerson";
import {
	readableProgramMessage,
	waitingProgramStatusNotice,
	workingProgramMessage,
} from "@/lib/agents/programStatus";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";
import { compactDuration } from "@/lib/ui/moment";

export type AgentNow =
	/** It works, as its mark names it: what its program reports it is doing
	 * and since when it works, where the app knows them. `unconfirmed` while
	 * its Host has had no sign of activity for long: it may be stuck. */
	| { kind: "responding"; display: "working" | "connecting"; reported?: string; sinceMs?: number; unconfirmed?: true }
	/** It waits for its person: the wait as its mark names it, and the
	 * program's own words for it when they say something. */
	| { kind: "waits"; display: AgentDisplayState; reported?: string }
	/** Its session ended, or this window can't reach it: each as its mark
	 * names it, so one that can't be reached is never called ended. */
	| { kind: "away"; display: "exited" | "unknown" };

/** What the app holds of the agent. */
export interface AgentNowFacts {
	runtime?: Pick<HmuxAgentRuntimeState, "lifecycle" | "programStatus"> &
		Partial<Pick<HmuxAgentRuntimeState, "activity" | "backgroundWork" | "progress">>;
	/** Whether a live stream supports `runtime`; without one its program's
	 * last report may be long over and its words are not repeated. */
	observed?: boolean;
	/** When the person's message it has yet to answer was sent. */
	askedAtMs?: number;
	/** Its session's activity time, as the store holds it (`sessionActivity`):
	 * for a session its Host runs, when this window saw its turn start or end
	 * (`hostTurnMoved`). A Chat's moves while its words arrive. */
	activityAtMs?: number;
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

/** What a Work row says of its agent (#3407). */
export type RowAgentNow =
	| Extract<AgentNow, { kind: "responding" }>
	| {
			/** `exitedUnexpectedly`: its provider exited on its own, as its
			 * Host recorded. */
			kind: "notRunning" | "exitedUnexpectedly" | "unreached";
			/** The person's message is the newest, and waits for it. */
			messageWaits: boolean;
			/** It takes the newest words' place; else only the row's
			 * accessible name says it, beside its mark. */
			inPlace: boolean;
	  };

/** What a Work row says of its agent, as the line under its conversation
 * reads it (`agentNow`). A working agent's line takes the newest words'
 * place (#3337). An ended agent's or an unreachable one's state does where
 * it changes what the person should expect: their message waits, or the
 * computer can't be reached; and where the row has no words. Its own last
 * words stay otherwise, as the summary the person comes back for. An
 * unreachable agent is never called ended (#819), and an unknown state alone
 * is no proof of that: each Host session reads so until this window first
 * sees it, so only a backend said to reach nothing (`unreachable`) is.
 * Words of the agent's that wait for the person (unread, an open question, a
 * row marked unread) keep their place. One whose provider exited on its own
 * (`exitedAlone`, its Host's record of it) says so whatever its last state
 * read: that process is gone (`needsPersonOf`). `words`: the row has newest
 * words; `mine`: they are the person's. */
export function rowAgentNow(
	now: AgentNow | null | undefined,
	{
		words,
		mine,
		wordsWait,
		unreachable,
		exitedAlone = false,
	}: { words: boolean; mine: boolean; wordsWait: boolean; unreachable: boolean; exitedAlone?: boolean },
): RowAgentNow | undefined {
	const away = (kind: Exclude<RowAgentNow["kind"], "responding">): RowAgentNow => ({
		kind,
		messageWaits: mine,
		inPlace: mine || !words || (kind === "unreached" && !wordsWait),
	});
	if (exitedAlone) return away("exitedUnexpectedly");
	if (now?.kind === "responding") return wordsWait && !mine ? undefined : now;
	if (now?.kind !== "away") return undefined;
	const kind = now.display === "exited" ? "notRunning" : unreachable ? "unreached" : undefined;
	return kind && away(kind);
}

/** How long a working agent has worked, for a list's row: the line's own
 * time without its seconds ("9 min", "1 hr 5 min" in English), and nothing in
 * its first minute. A row is read at a glance and its clock ticks twice a minute. */
export function workedFor(sinceMs: number | undefined, nowMs: number): string {
	const ms = sinceMs === undefined ? 0 : nowMs - sinceMs;
	if (ms < 60_000) return "";
	return ms < 3_600_000 ? compactDuration([[Math.floor(ms / 60_000), "minute"]]) : formatWorkedDuration(ms);
}

/** At rest there is no line. */
export function agentNow(
	display: AgentDisplayState,
	facts: AgentNowFacts = {},
): AgentNow | undefined {
	const { runtime, observed } = facts;
	if (display === "working" || display === "connecting") {
		const reported = workingProgramMessage(runtime, observed);
		const sinceMs = workingSinceMs(facts);
		// As the pane's own badge reads it, and never from a snapshot no live
		// stream supports.
		const unconfirmed =
			observed !== false &&
			runtime?.lifecycle === "running" &&
			runtime.activity === "working" &&
			runtime.progress?.progress_unconfirmed === true;
		return {
			kind: "responding",
			display,
			...(reported ? { reported } : {}),
			...(sinceMs !== undefined ? { sinceMs } : {}),
			...(unconfirmed ? { unconfirmed: true } : {}),
		};
	}
	if (waitsForPerson(display)) {
		const message = waitingProgramStatusNotice(runtime, observed)?.message;
		return {
			kind: "waits",
			display,
			...(message && readableProgramMessage(message) ? { reported: message } : {}),
		};
	}
	if (display === "exited" || display === "unknown") return { kind: "away", display };
	return undefined;
}
