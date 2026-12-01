// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from "vitest";
import {
	createDockviewGridRow,
	type DockviewGridRow,
} from "@/test/dockviewGridRow";
import { installPaneFocusProbe } from "./paneFocusProbe";
import { workspacePerformance } from "./workspacePerformance";

const last = <T>(values: readonly T[]) => values[values.length - 1];

let row: DockviewGridRow | undefined;
afterEach(() => {
	row?.dispose();
	row = undefined;
	vi.restoreAllMocks();
});

function probe() {
	row = createDockviewGridRow(["a", "b"]);
	const { api } = row;
	const begin = vi.spyOn(workspacePerformance, "beginPaneFocus");
	const commit = vi.spyOn(workspacePerformance, "markPaneFocusCommit");
	const space = { active: true, selected: [] as (string | undefined)[] };
	const select = vi.fn((panel?: { id: string }) =>
		space.selected.push(panel?.id),
	);
	installPaneFocusProbe(api, {
		desktopId: "space",
		isActive: () => space.active,
		isDisposing: () => false,
		select,
	});
	const activate = (id: string) => api.getPanel(id)!.api.setActive();
	const measured = () => begin.mock.calls.map(([, panelId]) => panelId);
	// Dockview also replays its last active-panel event to a new subscriber.
	const installed = space.selected.length;
	const changes = () => space.selected.slice(installed);
	return { api, begin, commit, select, space, activate, measured, changes };
}

describe("installPaneFocusProbe", () => {
	it("hands the active pane to select now and on every change", () => {
		const { space, activate, changes } = probe();
		expect(last(space.selected)).toBe("b");
		activate("a");
		activate("b");
		expect(changes()).toEqual(["a", "b"]);
	});

	it("times a handoff between existing panes around select", () => {
		const { begin, commit, select, activate, measured } = probe();
		activate("a");
		expect(measured()).toEqual(["a"]);
		expect(begin).toHaveBeenCalledWith("space", "a", false);
		const sequence = begin.mock.results[0]!.value as number;
		expect(commit).toHaveBeenCalledWith(sequence);
		const selectedAt = last(select.mock.invocationCallOrder)!;
		expect(begin.mock.invocationCallOrder[0]).toBeLessThan(selectedAt);
		expect(selectedAt).toBeLessThan(commit.mock.invocationCallOrder[0]!);
	});

	it("leaves a new pane's first activation, terminals and background Spaces unmeasured", () => {
		const { api, space, activate, measured, changes } = probe();
		api.addPanel({
			id: "added",
			component: "test",
			position: { referencePanel: "b", direction: "right" },
		});
		api.addPanel({
			id: "shell",
			component: "terminal",
			position: { referencePanel: "added", direction: "right" },
		});
		activate("added");
		activate("shell");
		space.active = false;
		activate("a");
		expect(changes()).toEqual(["added", "shell", "added", "shell", "a"]);
		expect(measured()).toEqual(["added"]);
	});
});
