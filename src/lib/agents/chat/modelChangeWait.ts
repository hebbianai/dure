/** What a change of model waits for: the agent's background work, text typed in
 * its terminal, or its rest. A word, as a phone's row carries it too. */
export type ModelWaitAfter = "work" | "input" | "rest";

/** The word for a backend's reason to hold the change. */
export function modelWaitAfter(reason: string | undefined): ModelWaitAfter {
	if (reason === "agent_background_work") return "work";
	return reason === "agent_input_pending" ? "input" : "rest";
}

/** The two sentences of a change of model that waits (#4621), for the desktop's
 * card and the phone's: after what it comes, with `{model}`, and who tells the
 * agent to go on then. A phone reads a word it doesn't know as `rest`. */
export function modelWaitKeys(after: string, told: boolean): readonly [until: string, then: string] {
	const until =
		after === "work"
			? "agents.chat.recovery.goOnWithModelAfterWork"
			: after === "input"
				? "agents.chat.recovery.goOnWithModelAfterInput"
				: "agents.chat.recovery.goOnWithModelAfterRest";
	if (!told) return [until, "agents.chat.recovery.goOnWithModelThenTell"];
	// Text that is sent is what the agent goes on with, so nothing is added.
	return [
		until,
		after === "input"
			? "agents.chat.recovery.goOnWithModelThenToldIfCleared"
			: "agents.chat.recovery.goOnWithModelThenTold",
	];
}
