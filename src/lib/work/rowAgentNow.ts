// What a Work row says of its agent (#3407), for the desktop's list and the
// phone's alike. It imports no store, i18n or React, so the phone's build can
// share it; `agentNow` is the desktop's reading of the agent.
import {
	isFailedDisplayState,
	type RestingAfterFailure,
} from "@/lib/agents/agentStateModel";
import type { AgentNow, AgentStop } from "@/lib/work/agentNow";

/** An agent that isn't running or can't be reached, as its Work row says it. */
export interface RowAgentAway {
	/** `exitedUnexpectedly`: its provider exited on its own, as its Host
	 * recorded. */
	kind: "notRunning" | "exitedUnexpectedly" | "unreached";
	/** The person's message is the newest, and it hasn't received it. */
	messageWaits: boolean;
	/** It takes the newest words' place; else only the row's accessible name
	 * says it, beside its mark. */
	inPlace: boolean;
	/** Since when it rests, for one that isn't running because its backend put
	 * it to rest (#3928). */
	restingSinceMs?: number;
	/** Its last turn had failed before the rest, and the row says that (#4550). */
	restsAfterFailure?: RestingAfterFailure;
}

/** What a Work row says of its agent (#3407). */
export type RowAgentNow =
	| Extract<AgentNow, { kind: "responding" | "continues" }>
	/** It stopped on an error, and only a person moves it on (#4550). */
	| ({ kind: "stopped"; atLimit?: true } & AgentStop)
	| RowAgentAway;

/** What a Work row says of its agent, as the line under its conversation
 * reads it (`agentNow`). A working agent's line takes the newest words'
 * place (#3337). An ended agent's or an unreachable one's state does where
 * it changes what the person should expect: their message has no answer, or the
 * computer can't be reached; and where the row has no words. Its own last
 * words stay otherwise, as the summary the person comes back for. An
 * unreachable agent is never called ended (#819), and an unknown state alone
 * is no proof of that: each Host session reads so until this window first
 * sees it, so only a backend said to reach nothing (`unreachable`) is.
 * Words of the agent's that wait for the person (unread, an open question, a
 * row marked unread) keep their place. One whose provider exited on its own
 * (`exitedAlone`, its Host's record of it) says so whatever its last state
 * read: that process is gone (`needsPersonOf`). An error takes the
 * newest words' place even while they are unread: they don't say why the
 * agent stopped, and the row's count still says they wait. Only a question of
 * the agent's stays, as its answer moves the agent on. A rest after the error
 * changes neither. One its backend
 * continues by itself says when, as a working one says that it works.
 * `words`: the row has newest words; `messageWaits`: the agent hasn't
 * received the person's message; `unanswered`: it has no answer yet, received
 * or not; `asks`: a question of the agent's is open. */
export function rowAgentNow(
	now: AgentNow | null | undefined,
	{
		words,
		messageWaits,
		unanswered = messageWaits,
		wordsWait,
		asks = false,
		unreachable,
		exitedAlone = false,
	}: {
		words: boolean;
		messageWaits: boolean;
		unanswered?: boolean;
		wordsWait: boolean;
		asks?: boolean;
		unreachable: boolean;
		exitedAlone?: boolean;
	},
): RowAgentNow | undefined {
	const away = (kind: RowAgentAway["kind"]): RowAgentAway => ({
		kind,
		messageWaits,
		inPlace: unanswered || !words || (kind === "unreached" && !wordsWait),
	});
	if (exitedAlone) return away("exitedUnexpectedly");
	if (now?.kind === "away" && now.restingSinceMs !== undefined)
		return {
			...away("notRunning"),
			restingSinceMs: now.restingSinceMs,
			// The person's message wakes it, so that it waits says more.
			...(now.restsAfterFailure && !messageWaits && !asks ? { inPlace: true, restsAfterFailure: now.restsAfterFailure } : {}),
		};
	if (now?.kind === "responding" || now?.kind === "continues") return wordsWait && !unanswered ? undefined : now;
	if (now?.kind === "waits" && isFailedDisplayState(now.display)) {
		return asks
			? undefined
			: {
					kind: "stopped",
					...(now.display === "limit" ? { atLimit: true as const } : {}),
					...now.stop,
				};
	}
	if (now?.kind !== "away") return undefined;
	const kind = now.display === "exited" ? "notRunning" : unreachable ? "unreached" : undefined;
	return kind && away(kind);
}
