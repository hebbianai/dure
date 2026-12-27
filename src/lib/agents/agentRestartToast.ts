// The one toast that says how the restart a person asked of an agent goes.

import type {
	AgentUpdateCandidate,
	AgentUpdateRowState,
} from "@/lib/agents/agentUpdate";
import { agentRestartText } from "@/lib/agents/agentUpdateText";
import { dismissToast, showErrorToast, showToast } from "@/lib/toast";

/** What was last said of each agent's restart, and the toast that says it. */
const said = new Map<string, { id: number; text: string }>();

export function clearRestartToast(agentId: string): void {
	const before = said.get(agentId);
	if (!before) return;
	dismissToast(before.id);
	said.delete(agentId);
}

export function sayRestart(
	agentId: string,
	text: string,
	paneId?: string,
	failed = false,
): void {
	clearRestartToast(agentId);
	const report = failed ? showErrorToast : showToast;
	const id = paneId ? report(text, { paneId }) : report(text);
	said.set(agentId, { id, text });
}

function say(agentId: string, text: string, state: AgentUpdateRowState): void {
	const failed = state.kind === "refused" || state.kind === "start_failed";
	sayRestart(agentId, text, undefined, failed);
	if (state.kind === "updated") said.delete(agentId);
}

/** The person asked for the restart: says what it waits for, in place of what
 * was said of an earlier one. `stoppedAt` names the agent the update stopped
 * at, which it waits behind. */
export function sayRestartAsked(
	candidate: AgentUpdateCandidate,
	state: AgentUpdateRowState,
	stoppedAt?: string,
): void {
	say(candidate.agentId, agentRestartText(candidate, state, stoppedAt), state);
}

/** The backend answered it: says so in place of what was said before, unless
 * that said the same. */
export function sayRestartAnswered(
	candidate: AgentUpdateCandidate,
	state: AgentUpdateRowState,
): void {
	const text = agentRestartText(candidate, state);
	if (said.get(candidate.agentId)?.text !== text)
		say(candidate.agentId, text, state);
}
