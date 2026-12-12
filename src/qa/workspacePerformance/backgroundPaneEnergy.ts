import { hmux } from "@/lib/ipc";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { type EnergyModeSession, runEnergyWindows } from "./energyWindows";
import type { WorkspacePerformanceFixture } from "./fixture";
import { visitSpace } from "./retention";

/** Gives every pane on screen the person's attention once and leaves the last
 * one with it, so each pane tells the native client again where it stands.
 * `publish` sends what they say. */
async function tourPanes(
	fixture: WorkspacePerformanceFixture,
	publish: typeof hmux.setStructuredTerminalBackground,
) {
	await visitSpace(fixture, fixture.activeSpaceId);
	const panes = fixture.panelIdsByDesktop[fixture.activeSpaceId];
	const original = hmux.setStructuredTerminalBackground;
	const background = new Set<string>();
	hmux.setStructuredTerminalBackground = (observerId, isBackground) => {
		if (isBackground) background.add(observerId);
		else background.delete(observerId);
		return publish(observerId, isBackground);
	};
	try {
		for (const id of panes) {
			const panel = getDockview(fixture.activeSpaceId)?.getPanel(id);
			if (!panel) throw new Error(`background panes: missing pane ${id}`);
			panel.api.setActive();
			// A pane publishes after it rendered its new role.
			await new Promise((resolve) => setTimeout(resolve, 200));
		}
	} finally {
		hmux.setStructuredTerminalBackground = original;
	}
	if (background.size !== panes.length - 1) {
		throw new Error(
			`background panes: ${background.size} of ${panes.length - 1} panes published`,
		);
	}
}

/** Counts the records that reach the WebView, and how often and how long
 * apart the panes nobody works in show a new picture. */
function observePanes(fixture: WorkspacePerformanceFixture): EnergyModeSession {
	const next = hmux.nextStructuredTerminalRecord;
	const counts = { records: 0, backgroundPaints: 0 };
	const gaps: number[] = [];
	const paintedAt = new Map<Node, number>();
	hmux.nextStructuredTerminalRecord = async (observerId) => {
		const record = await next(observerId);
		counts.records += 1;
		return record;
	};
	const painted = new MutationObserver((mutations) => {
		const now = performance.now();
		for (const { target } of mutations) {
			const last = paintedAt.get(target);
			if (last !== undefined) gaps.push(now - last);
			paintedAt.set(target, now);
			counts.backgroundPaints += 1;
		}
	});
	const background =
		fixture.panelIdsByDesktop[fixture.activeSpaceId].slice(0, -1);
	for (const id of background) {
		const surface = getDockview(fixture.activeSpaceId)
			?.getPanel(id)
			?.group.element.querySelector(
				"[data-testid=structured-terminal-viewport]",
			);
		if (!surface) throw new Error(`background panes: missing terminal ${id}`);
		painted.observe(surface, {
			attributeFilter: ["data-projection-revision"],
		});
	}
	return {
		counters: () => ({ ...counts }),
		levels: () => ({
			backgroundPanes: background.length,
			medianPaintGapMs: Math.round(
				gaps.sort((a, b) => a - b)[Math.floor(gaps.length / 2)] ?? 0,
			),
		}),
		close: async () => {
			painted.disconnect();
			hmux.nextStructuredTerminalRecord = next;
		},
	};
}

/** What panes on screen cost while the person works in one of them and every
 * agent redraws.
 *
 * - `every_frame`: the panes nobody works in take each frame, as they did
 *   before #1599.
 * - `paced`: the same panes as the product paces them. */
export function runBackgroundPaneEnergy(fixture: WorkspacePerformanceFixture) {
	return runEnergyWindows("background_panes", fixture.scenario.terminalCount, {
		every_frame: async () => {
			const publish = hmux.setStructuredTerminalBackground;
			await tourPanes(fixture, (observerId) => publish(observerId, false));
			return observePanes(fixture);
		},
		paced: async () => {
			await tourPanes(fixture, hmux.setStructuredTerminalBackground);
			return observePanes(fixture);
		},
	});
}
