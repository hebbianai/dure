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

export type AgentNow =
	/** It works on the person's message: what its program reports it is
	 * doing, and since when its turn runs, where the app knows them. */
	| { kind: "responding"; reported?: string; sinceMs?: number }
	/** It waits for its person: the wait as its mark names it, and the
	 * program's own words for it when they say something. */
	| { kind: "waits"; display: AgentDisplayState; reported?: string }
	/** Its session ended. */
	| { kind: "ended" };

/** What the app holds of an agent it runs. */
export interface AgentNowFacts {
	runtime?: Pick<HmuxAgentRuntimeState, "lifecycle" | "programStatus">;
	/** Whether a live stream supports `runtime`; without one its program's
	 * last report may be long over and its words are not repeated. */
	observed?: boolean;
	/** When its latest turn moved: began, ended, or took a prompt. */
	turnAtMs?: number;
}

/** At rest, or when the app can't tell, there is no line. */
export function agentNow(
	display: AgentDisplayState,
	{ runtime, observed, turnAtMs }: AgentNowFacts = {},
): AgentNow | undefined {
	if (display === "working" || display === "connecting") {
		const reported = workingProgramMessage(runtime, observed);
		return {
			kind: "responding",
			...(reported ? { reported } : {}),
			...(turnAtMs !== undefined ? { sinceMs: turnAtMs } : {}),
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
	if (display === "exited") return { kind: "ended" };
	return undefined;
}
