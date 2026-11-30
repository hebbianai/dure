// @vitest-environment jsdom

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { movingPanels } from "@/lib/workspace/dock/dockRegistry";
import { useStore } from "@/store";
import {
	createDockviewGridRow,
	type DockviewGridRow,
} from "@/test/dockviewGridRow";
import { installPaneRemovalCleanup } from "./paneRemovalCleanup";

let row: DockviewGridRow | undefined;
beforeEach(() => {
	useStore.setState((state) => ({
		pinnedPanes: { "space:a": true, "space:b": true, "other:a": true },
		uiPrefs: { ...state.uiPrefs, onboardingDismissed: false },
	}));
});
afterEach(() => {
	row?.dispose();
	row = undefined;
	movingPanels.clear();
});

function space(ids: string[]) {
	row = createDockviewGridRow(ids);
	const { api } = row;
	const state = { replacing: false };
	installPaneRemovalCleanup(api, {
		desktopId: "space",
		replacingPanes: () => state.replacing,
	});
	const close = (id: string) => api.removePanel(api.getPanel(id)!);
	return { api, state, close };
}

const pins = () => useStore.getState().pinnedPanes;
const guideDismissed = () => useStore.getState().uiPrefs.onboardingDismissed;

describe("installPaneRemovalCleanup", () => {
	it("forgets only a closed pane's pin in its own Space", () => {
		const { close } = space(["a", "b"]);
		close("a");
		expect(pins()).toEqual({ "space:b": true, "other:a": true });
	});

	it("keeps pins of panes that move or are replaced by a replay", () => {
		const { state, close } = space(["a", "b"]);
		movingPanels.add("a");
		close("a");
		state.replacing = true;
		close("b");
		expect(pins()).toEqual({
			"space:a": true,
			"space:b": true,
			"other:a": true,
		});
	});

	it("records the guide's dismissal when it closes, not when it moves", () => {
		const { api, close } = space(["a"]);
		const addGuide = (id: string) =>
			api.addPanel({
				id,
				component: "onboarding",
				position: { referencePanel: "a", direction: "right" },
			});
		addGuide("moving-guide");
		movingPanels.add("moving-guide");
		close("moving-guide");
		expect(guideDismissed()).toBe(false);
		addGuide("guide");
		close("guide");
		expect(guideDismissed()).toBe(true);
	});

	// Last: the unload flag lasts for the rest of the module's life.
	it("keeps pins while the app unloads", () => {
		const { close } = space(["a", "b"]);
		window.dispatchEvent(new Event("beforeunload"));
		close("a");
		expect(pins()["space:a"]).toBe(true);
	});
});
