import {
	clearMaintenanceLaneInterval,
	setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import { useStore } from "@/store";

/** A stretch longer than this is a missed transition, not work. */
const LONGEST_WORK_STRETCH_MS = 6 * 3600_000;

/**
 * Adds the time Agents spend working to the app's statistics. Every window
 * projects the same agent activity, but the statistics are one durable app
 * fact, so only the main window counts them: a second counter would add the
 * same work again.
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
		30_000,
		"agent-work-time-flush",
	);
	window.addEventListener("pagehide", flushActiveMs);
	const stopWorkingWatch = useStore.subscribe((state, previous) => {
		if (state.agentActivity === previous.agentActivity) return;
		for (const agent of state.agents) {
			const activity = state.agentActivity[agent.id];
			const prior = previous.agentActivity[agent.id];
			if (activity === "working" && prior !== "working") {
				workStart.set(agent.id, Date.now());
			} else if (activity !== "working" && prior === "working") {
				const t0 = workStart.get(agent.id);
				if (t0) {
					workStart.delete(agent.id);
					const dt = Date.now() - t0;
					if (dt > 0 && dt < LONGEST_WORK_STRETCH_MS) pendingActiveMs += dt;
				}
			}
		}
	});

	return () => {
		stopWorkingWatch();
		clearMaintenanceLaneInterval(activeMsFlushTimer);
		window.removeEventListener("pagehide", flushActiveMs);
		flushActiveMs();
	};
}
