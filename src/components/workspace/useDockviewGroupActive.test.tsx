// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { createDockview, type DockviewApi } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useDockviewGroupActive } from "./useDockviewGroupActive";

let dock: DockviewApi;
beforeEach(() => {
	dock = createDockview(document.createElement("div"), {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	dock.layout(800, 600);
});
afterEach(() => {
	cleanup();
	dock.dispose();
});

type Position = Parameters<DockviewApi["addPanel"]>[0]["position"];
const add = (id: string, position?: Position) =>
	dock.addPanel({ id, component: "pane", position });
const inFocus = (panel: ReturnType<typeof add>) =>
	renderHook(() => useDockviewGroupActive(panel.api)).result;

// Against a real dock: its events, not a stand-in's, are what went missing.
describe("useDockviewGroupActive", () => {
	it("follows the focus from group to group", () => {
		const left = add("left");
		const right = add("right", { referencePanel: "left", direction: "right" });
		const [l, r] = [inFocus(left), inFocus(right)];
		expect([l.current, r.current]).toEqual([false, true]);
		act(() => left.group.api.setActive());
		expect([l.current, r.current]).toEqual([true, false]);
	});

	it("sees a pane opened in the group in focus lose it", () => {
		const left = add("left");
		const right = add("right", { referencePanel: "left", direction: "right" });
		act(() => left.group.api.setActive());
		// "Replace with agent": the new pane joins the group before the old one goes.
		const replaced = add("replaced", {
			referencePanel: "left",
			direction: "within",
		});
		const shown = inFocus(replaced);
		act(() => dock.removePanel(left));
		expect(shown.current).toBe(true);
		act(() => right.group.api.setActive());
		expect(shown.current).toBe(false);
	});

	it("follows a pane that moves to another group", () => {
		const left = add("left");
		const tab = add("tab", { referencePanel: "left", direction: "within" });
		const right = add("right", { referencePanel: "left", direction: "right" });
		const moved = inFocus(tab);
		expect(moved.current).toBe(false);
		act(() => tab.api.moveTo({ group: right.group, skipSetActive: true }));
		expect(moved.current).toBe(true);
		act(() => left.group.api.setActive());
		expect(moved.current).toBe(false);
	});
});
