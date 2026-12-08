import { hmux } from "@/lib/ipc";
import { getWorkspacePerformanceSnapshot } from "@/lib/workspace/performance/workspacePerformance";
import { type EnergyModeSession, runEnergyWindows } from "./energyWindows";
import type { WorkspacePerformanceFixture } from "./fixture";
import { tourSpaces } from "./retention";

/** What panes cost in Spaces that are not on screen, while every agent redraws.
 *
 * - `shown_only`: only the Space on screen has been visited.
 * - `every_frame`: every Space was visited, and the hidden panes that stayed
 *   attached read each frame. This is what the app did before #1397.
 * - `held`: the same panes as the product reads them today.
 */
export function runHiddenSpaceEnergy(fixture: WorkspacePerformanceFixture) {
	let toured = false;
	const reading = (hiddenFlag: (hidden: boolean) => boolean) =>
		async (): Promise<EnergyModeSession> => {
			const original = hmux.nextStructuredTerminalRecord;
			const counts = { shownRecords: 0, hiddenRecords: 0 };
			hmux.nextStructuredTerminalRecord = async (observerId, hidden) => {
				const record = await original(observerId, hiddenFlag(hidden));
				counts[hidden ? "hiddenRecords" : "shownRecords"] += 1;
				return record;
			};
			return {
				counters: () => ({ ...counts }),
				levels: () => ({
					attachedPanes: getWorkspacePerformanceSnapshot().totals.hmuxObservers,
				}),
				close: async () => {
					hmux.nextStructuredTerminalRecord = original;
				},
			};
		};
	const visited = (enter: () => Promise<EnergyModeSession>) => async () => {
		if (!toured) await tourSpaces(fixture);
		toured = true;
		return enter();
	};
	return runEnergyWindows("hidden_spaces", fixture.scenario.terminalCount, {
		shown_only: reading((hidden) => hidden),
		every_frame: visited(reading(() => false)),
		held: visited(reading((hidden) => hidden)),
	});
}
