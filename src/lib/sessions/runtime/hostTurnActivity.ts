import { compareDecimalStrings } from "@/lib/decimalString";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";

/** Whether the Host's projection shows a session's turn starting or ending
 * between two observations: the activity time a row shows when no Chat dated
 * it, as for a Claude started in a plain shell (#1277). A first observation,
 * such as a reattach replaying a turn already running, is no turn: it began
 * before the UI saw it, and a new Host generation starts its own count. */
export function hostTurnMoved(
	previous: HmuxAgentRuntimeState | undefined,
	next: HmuxAgentRuntimeState,
): boolean {
	if (!previous || previous.terminalEpoch !== next.terminalEpoch) return false;
	if (next.activity === "working" && previous.activity !== "working")
		return true;
	return (
		compareDecimalStrings(
			next.turnCompletedCount ?? "0",
			previous.turnCompletedCount ?? "0",
		) > 0
	);
}
