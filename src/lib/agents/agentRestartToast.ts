// The one toast that says how the restart a person asked of an agent goes.

import type {
	AgentUpdateCandidate,
	AgentUpdateRowState,
} from "@/lib/agents/agentUpdate";
import { agentRestartText } from "@/lib/agents/agentUpdateText";
import { dismissToast, showErrorToast, showToast } from "@/lib/toast";

/** Agent id → its toast, which the next word on its restart replaces. */
const shown = new Map<string, number>();

/** Says `state` of the restart in place of what was said of it before.
 * `stoppedAt` names the agent the update stopped at, which it waits behind. */
export function sayAgentRestart(
	candidate: AgentUpdateCandidate,
	state: AgentUpdateRowState,
	stoppedAt?: string,
): void {
	const { agentId } = candidate;
	const before = shown.get(agentId);
	if (before !== undefined) dismissToast(before);
	const text = agentRestartText(candidate, state, stoppedAt);
	if (state.kind === "refused" || state.kind === "start_failed") {
		shown.delete(agentId);
		showErrorToast(text);
		return;
	}
	const id = showToast(text);
	if (state.kind === "updated") shown.delete(agentId);
	else shown.set(agentId, id);
}
