import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { registerWindowWorkCheckpoint } from "@/lib/persistence/windowWorkCheckpoint";
import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { useStore } from "@/store";

/** A stretch longer than this is a missed transition, not work. */
const LONGEST_WORK_STRETCH_MS = 6 * 3600_000;

/** Flush accumulated work time at most every 5 minutes (plus pagehide/unmount). */
export const WORK_TIME_FLUSH_INTERVAL_MS = 300_000;

/**
 * Adds the time Agents spend working to the app's statistics. The
 * statistics are one durable app fact, so only the main window counts
 * them: a second counter would add the same work again. It counts from the
 * display states the main window resolves, which read a chat Agent from its
 * backend's tier whether or not its pane is open in this window.
 */
export function installAgentWorkTimeStats(): () => void {
	const workStart = new Map<string, number>();
	let pendingActiveMs = 0;
	const flushActiveMs = () => {
		if (pendingActiveMs <= 0) return;
		const dt = pendingActiveMs;
		pendingActiveMs = 0;
		useStore.getState().bumpStats({ activeMs: dt });
	};
	const activeMsFlushTimer = setMaintenanceLaneInterval(
		flushActiveMs,
		WORK_TIME_FLUSH_INTERVAL_MS,
		"agent-work-time-flush",
	);
	window.addEventListener("pagehide", flushActiveMs);
	const unregisterCheckpoint = registerWindowWorkCheckpoint(async () => {
		flushActiveMs();
		return () => {};
	});
	const stopWorkingWatch = useAgentAttention.subscribe((state, previous) => {
		if (state.displayStates === previous.displayStates) return;
		const agentIds = new Set([
			...Object.keys(previous.displayStates),
			...Object.keys(state.displayStates),
		]);
		for (const agentId of agentIds) {
			const working = state.displayStates[agentId] === "working";
			const wasWorking = previous.displayStates[agentId] === "working";
			if (working && !wasWorking) {
				workStart.set(agentId, Date.now());
			} else if (!working && wasWorking) {
				const t0 = workStart.get(agentId);
				if (t0 === undefined) continue;
				workStart.delete(agentId);
				const dt = Date.now() - t0;
				if (dt > 0 && dt < LONGEST_WORK_STRETCH_MS) pendingActiveMs += dt;
			}
		}
	});

	return () => {
		stopWorkingWatch();
		clearMaintenanceLaneInterval(activeMsFlushTimer);
		unregisterCheckpoint();
		window.removeEventListener("pagehide", flushActiveMs);
		flushActiveMs();
	};
}
