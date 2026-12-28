import { hmux } from "@/lib/ipc";
import { getWorkspacePerformanceSnapshot } from "@/lib/workspace/performance/workspacePerformance";
import { type EnergyModeSession, runEnergyWindows } from "./energyWindows";
import type { WorkspacePerformanceFixture } from "./fixture";
import { tourSpaces } from "./retention";

const attachedPanes = () => ({
	attachedPanes: getWorkspacePerformanceSnapshot().totals.hmuxObservers,
});

/** Attaches every pane that hides from now on with `hiddenAccess`, and counts
 * the records each kind of attachment hands to the WebView. */
function countRecords(hiddenAccess: "hidden" | "read_only"): EnergyModeSession {
	const attach = hmux.attachStructuredTerminal;
	const next = hmux.nextStructuredTerminalRecord;
	const hiddenObservers = new Set<string>();
	const counts = { shownRecords: 0, hiddenRecords: 0 };
	hmux.attachStructuredTerminal = (request) => {
		if (request.access !== "hidden") return attach(request);
		hiddenObservers.add(request.observerId);
		return attach({ ...request, access: hiddenAccess });
	};
	hmux.nextStructuredTerminalRecord = async (observerId) => {
		const record = await next(observerId);
		counts[
			hiddenObservers.has(observerId) ? "hiddenRecords" : "shownRecords"
		] += 1;
		return record;
	};
	return {
		counters: () => ({ ...counts }),
		levels: attachedPanes,
		close: async () => {
			hmux.attachStructuredTerminal = attach;
			hmux.nextStructuredTerminalRecord = next;
		},
	};
}

/** What panes cost in Spaces that are not on screen, while every agent redraws.
 *
 * - `unvisited`: only the Space on screen was opened. The app may still keep a
 *   neighbouring Space ready; `attachedPanes` says how many panes are attached.
 * - `every_frame`: every Space was visited, and the hidden panes that stayed
 *   attached take each frame, as they did before #1397. The native client
 *   decodes a record once in every mode, so this is cheaper than the old app.
 * - `held`: the product's hidden attachment. Its count includes state changes
 *   and, on older Hosts or gateways, paced frames. A quiet observer can have
 *   zero records even while the terminal redraws.
 *
 * A pane takes its access when it hides, so each of the last two modes starts
 * with a visit to every Space. */
export function runHiddenSpaceEnergy(fixture: WorkspacePerformanceFixture) {
	const visited = (hiddenAccess: "hidden" | "read_only") => async () => {
		const session = countRecords(hiddenAccess);
		await tourSpaces(fixture);
		return session;
	};
	return runEnergyWindows("hidden_spaces", fixture.scenario.terminalCount, {
		unvisited: async () => ({
			levels: attachedPanes,
			close: async () => undefined,
		}),
		every_frame: visited("read_only"),
		held: visited("hidden"),
	});
}
