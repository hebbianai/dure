// @vitest-environment jsdom
import { createDockview, type DockviewApi } from "dockview-react";
import { afterEach, describe, expect, it } from "vitest";
import { popoutReturnTargetSpace } from "@/lib/workspace/window/popout";
import {
	panePopoutReturnCount,
	popoutReturnOwnerPanelId,
	type PopoutReturnLayoutApi,
} from "@/lib/workspace/window/popoutReturnPlacement";
import type { Space } from "@/types";

const containers: HTMLElement[] = [];

function createTestDockview(): DockviewApi {
	const container = document.createElement("div");
	document.body.appendChild(container);
	containers.push(container);
	const api = createDockview(container, {
		createComponent: () => {
			const element = document.createElement("div");
			return { element, init: () => {} };
		},
	});
	api.layout(900, 600);
	return api;
}

afterEach(() => {
	while (containers.length > 0) containers.pop()?.remove();
});

describe("popoutReturnOwnerPanelId and panePopoutReturnCount", () => {
	it("places the single Return action on the top-left visible pane across splits and maximizes", () => {
		const api = createTestDockview();
		api.addPanel({ id: "first", component: "t" });
		expect(panePopoutReturnCount(api, "first")).toBe(1);

		// Splitting right keeps Return on the left (top-left) pane with count 2.
		api.addPanel({
			id: "right",
			component: "t",
			position: { referencePanel: "first", direction: "right" },
		});
		expect(popoutReturnOwnerPanelId(api)).toBe("first");
		expect(panePopoutReturnCount(api, "first")).toBe(2);
		expect(panePopoutReturnCount(api, "right")).toBeNull();

		// Splitting below the first pane keeps top-left on the first pane with count 3.
		api.addPanel({
			id: "bottom-left",
			component: "t",
			position: { referencePanel: "first", direction: "below" },
		});
		expect(popoutReturnOwnerPanelId(api)).toBe("first");
		expect(panePopoutReturnCount(api, "first")).toBe(3);
		expect(panePopoutReturnCount(api, "bottom-left")).toBeNull();

		// Splitting left of the first pane moves top-left (and Return) to the new pane.
		api.addPanel({
			id: "far-left",
			component: "t",
			position: { referencePanel: "first", direction: "left" },
		});
		expect(popoutReturnOwnerPanelId(api)).toBe("far-left");
		expect(panePopoutReturnCount(api, "far-left")).toBe(4);
		expect(panePopoutReturnCount(api, "first")).toBeNull();

		// Maximizing the right pane moves Return onto the visible maximized pane.
		api.getPanel("right")?.api.maximize();
		expect(popoutReturnOwnerPanelId(api)).toBe("right");
		expect(panePopoutReturnCount(api, "right")).toBe(4);
		expect(panePopoutReturnCount(api, "far-left")).toBeNull();

		// Restoring returns Return to the top-left pane.
		api.exitMaximizedGroup();
		expect(popoutReturnOwnerPanelId(api)).toBe("far-left");
		expect(panePopoutReturnCount(api, "far-left")).toBe(4);
		expect(panePopoutReturnCount(api, "right")).toBeNull();

		// Closing top-left hands Return to the next top-left pane.
		api.getPanel("far-left")?.api.close();
		expect(popoutReturnOwnerPanelId(api)).toBe("first");
		expect(panePopoutReturnCount(api, "first")).toBe(3);
	});

	it("skips hidden leaves and falls back to the first panel when only floating panels exist", () => {
		const hiddenFirst: PopoutReturnLayoutApi = {
			panels: [{ id: "hidden" }, { id: "visible" }],
			groups: [],
			toJSON: () => ({
				grid: {
					root: {
						type: "branch",
						data: [
							{
								type: "leaf",
								visible: false,
								data: { views: ["hidden"], activeView: "hidden" },
							},
							{
								type: "leaf",
								visible: true,
								data: { views: ["visible"], activeView: "visible" },
							},
						],
					},
				},
			}),
		};
		expect(popoutReturnOwnerPanelId(hiddenFirst)).toBe("visible");
		expect(panePopoutReturnCount(hiddenFirst, "hidden")).toBeNull();
		expect(panePopoutReturnCount(hiddenFirst, "visible")).toBe(2);

		const floatingOnly: PopoutReturnLayoutApi = {
			panels: [{ id: "float-1" }, { id: "float-2" }],
			groups: [],
			toJSON: () => ({
				grid: { root: { type: "branch", data: [] } },
			}),
		};
		expect(popoutReturnOwnerPanelId(floatingOnly)).toBe("float-1");
		expect(panePopoutReturnCount(floatingOnly, "float-1")).toBe(2);
		expect(panePopoutReturnCount(floatingOnly, "float-2")).toBeNull();

		const hiddenDockedWithVisibleFloating: PopoutReturnLayoutApi = {
			panels: [{ id: "docked-hidden" }, { id: "float-inactive" }, { id: "float-active" }],
			groups: [
				{
					activePanel: { id: "docked-hidden" },
					panels: [{ id: "docked-hidden" }],
					api: { isVisible: false },
				},
				{
					activePanel: { id: "float-active" },
					panels: [{ id: "float-inactive" }, { id: "float-active" }],
					api: { isVisible: true },
				},
			],
			toJSON: () => ({
				grid: {
					root: {
						type: "leaf",
						visible: false,
						data: { views: ["docked-hidden"], activeView: "docked-hidden" },
					},
				},
			}),
		};
		expect(popoutReturnOwnerPanelId(hiddenDockedWithVisibleFloating)).toBe("float-active");
		expect(panePopoutReturnCount(hiddenDockedWithVisibleFloating, "docked-hidden")).toBeNull();
		expect(panePopoutReturnCount(hiddenDockedWithVisibleFloating, "float-active")).toBe(3);
	});
});

describe("popoutReturnTargetSpace", () => {
	const spaces: Space[] = [
		{ id: "main", name: "Main" },
		{ id: "work", name: "Work" },
		{ id: "pop-1", name: "cmd.exe", kind: "popout", originSpaceId: "work" },
		{ id: "pop-orphan", name: "zsh", kind: "popout", originSpaceId: "deleted" },
	];

	it("returns the origin regular Space when it still exists", () => {
		expect(popoutReturnTargetSpace(spaces, "pop-1")?.name).toBe("Work");
	});

	it("falls back to the first regular Space when the origin Space is gone", () => {
		expect(popoutReturnTargetSpace(spaces, "pop-orphan")?.name).toBe("Main");
	});

	it("returns undefined for non-popout Spaces or when no regular Space exists", () => {
		expect(popoutReturnTargetSpace(spaces, "main")).toBeUndefined();
		expect(
			popoutReturnTargetSpace(
				[{ id: "pop-only", name: "cmd", kind: "popout", originSpaceId: "gone" }],
				"pop-only",
			),
		).toBeUndefined();
	});
});
