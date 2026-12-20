// What the agent of a conversation is doing now, for the one line under its
// last message in the new Work screen (#2967). Read from the app's one
// display state and the runtime it already holds; nothing of its own.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { NEEDS_PERSON_DISPLAY_STATES } from "@/lib/agents/needsPerson";
import {
	readableProgramMessage,
	waitingProgramStatusNotice,
	workingProgramMessage,
} from "@/lib/agents/programStatus";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

export type AgentNow =
	/** It works: what its program reports it is doing, and since when the
	 * person's message waits for its answer, where the app knows them. */
	| { kind: "responding"; reported?: string; sinceMs?: number }
	/** It waits for its person: the wait as its mark names it, and the
	 * program's own words for it when they say something. */
	| { kind: "waits"; display: AgentDisplayState; reported?: string }
	/** Its session ended, or this window can't reach it: each as its mark
	 * names it, so one that can't be reached is never called ended. */
	| { kind: "away"; display: "exited" | "unknown" };

/** What the app holds of the agent. */
export interface AgentNowFacts {
	runtime?: Pick<HmuxAgentRuntimeState, "lifecycle" | "programStatus">;
	/** Whether a live stream supports `runtime`; without one its program's
	 * last report may be long over and its words are not repeated. */
	observed?: boolean;
	/** When the person's message it has yet to answer was sent. */
	askedAtMs?: number;
}

/** When the person's message the agent has yet to answer was sent: the
 * conversation's newest message, when it is theirs. The Chat counts from its
 * turn's message the same way; a Host's turn start is not held, and its last
 * activity moves within a turn. */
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

/** At rest there is no line. */
export function agentNow(
	display: AgentDisplayState,
	{ runtime, observed, askedAtMs }: AgentNowFacts = {},
): AgentNow | undefined {
	if (display === "working" || display === "connecting") {
		const reported = workingProgramMessage(runtime, observed);
		return {
			kind: "responding",
			...(reported ? { reported } : {}),
			...(askedAtMs !== undefined ? { sinceMs: askedAtMs } : {}),
		};
	}
	if (NEEDS_PERSON_DISPLAY_STATES.has(display)) {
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
