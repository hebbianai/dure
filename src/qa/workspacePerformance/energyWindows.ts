import energyPlans from "./energyPlans.json";

export type EnergyPhase = keyof typeof energyPlans;

export interface WorkspaceEnergyEvidence {
	phase: EnergyPhase;
	workload: "managed-shell-spinning-fake-tui";
	/** Sessions whose panes or observers the phase measures. */
	sessions: number;
	windowMs: number;
	windows: Array<{
		ordinal: number;
		mode: string;
		/** What the window itself observed, such as records read per second. */
		facts: Record<string, number>;
	}>;
}

/** One mode while it is in effect. */
export interface EnergyModeSession {
	/** Cumulative counters; each window reports their growth per second. */
	counters?(): Record<string, number>;
	/** Levels read once at the end of a window. */
	levels?(): Record<string, number>;
	close(): Promise<void>;
}

const pause = (ms: number) =>
	new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Runs the phase's planned windows in one app session, so modes compare under
 * the same machine load. Publishes `energy:<ordinal>:<mode>:start|end` around
 * each window so the native client can bracket it with process counters. */
export async function runEnergyWindows<Mode extends string>(
	phase: EnergyPhase,
	sessions: number,
	modes: Record<Mode, () => Promise<EnergyModeSession>>,
) {
	const status = window.__DURE_WORKSPACE_PERFORMANCE_QA__;
	if (!status) throw new Error("energy QA status missing");
	const plan = energyPlans[phase];
	const planned = plan.modes.map((mode) => {
		if (!(mode in modes)) {
			throw new Error(`energy plan names an unknown mode: ${mode}`);
		}
		return mode as Mode;
	});
	const evidence: WorkspaceEnergyEvidence = {
		phase,
		workload: "managed-shell-spinning-fake-tui",
		sessions,
		windowMs: plan.windowMs,
		windows: [],
	};
	status.energy = evidence;
	for (const [ordinal, mode] of planned.entries()) {
		status.phase = `energy_enter:${ordinal}:${mode}`;
		const session = await modes[mode]();
		try {
			await pause(plan.settleMs);
			const before = session.counters?.() ?? {};
			const startedAt = performance.now();
			status.phase = `energy:${ordinal}:${mode}:start`;
			await pause(plan.windowMs);
			const seconds = (performance.now() - startedAt) / 1_000;
			const after = session.counters?.() ?? {};
			const levels = session.levels?.() ?? {};
			status.phase = `energy:${ordinal}:${mode}:end`;
			await pause(plan.edgeHoldMs);
			evidence.windows.push({
				ordinal,
				mode,
				facts: {
					...levels,
					...Object.fromEntries(
						Object.entries(after).map(([name, value]) => [
							`${name}PerSecond`,
							Math.round(((value - (before[name] ?? 0)) / seconds) * 10) / 10,
						]),
					),
				},
			});
		} finally {
			await session.close();
		}
	}
}
