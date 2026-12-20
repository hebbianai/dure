import { hostTurnRuns } from "@/lib/agents/agentStateModel";
import { compareDecimalStrings } from "@/lib/decimalString";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";

/** Whether the Host's projection shows a session's turn starting or ending
 * between two observations: the activity time a row shows when no Chat dated
 * it. A turn that ends with work left raises no count, but the Host grants
 * `backgroundWork` only then. A first observation, such as a reattach
 * replaying a turn already running, is no turn: it began before the UI saw
 * it, and a new Host generation starts its own count. */
export function hostTurnMoved(
	previous: HmuxAgentRuntimeState | undefined,
	next: HmuxAgentRuntimeState,
): boolean {
	if (!previous || previous.terminalEpoch !== next.terminalEpoch) return false;
	if (hostTurnRuns(next) && !hostTurnRuns(previous)) return true;
	if (next.backgroundWork && !previous.backgroundWork) return true;
	return (
		compareDecimalStrings(
			next.turnCompletedCount ?? "0",
			previous.turnCompletedCount ?? "0",
		) > 0
	);
}
