// @vitest-environment jsdom

import type { DockviewApi } from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
	createDockviewGridRow,
	type DockviewGridRow,
} from "@/test/dockviewGridRow";
import { installPaneGroupDropRules } from "./paneGroupDropRules";

let row: DockviewGridRow | undefined;
afterEach(() => {
	row?.dispose();
	row = undefined;
});

type Listener = (event: never) => void;

/** Only the drag events the rules subscribe to, delivered by hand. */
function dragEvents() {
	const listeners: Record<string, Listener> = {};
	const on = (name: string) => (listener: Listener) => {
		listeners[name] = listener;
		return { dispose() {} };
	};
	const groups = ["own", "other"].map((id) => ({ id, api: { locked: false } }));
	installPaneGroupDropRules({
		groups,
		onWillShowOverlay: on("overlay"),
		onDidAddGroup: on("group"),
		onUnhandledDragOver: on("dragOver"),
	} as unknown as DockviewApi);
	return {
		groups,
		overlay(kind: string, group: { id: string } | undefined, data?: object) {
			const preventDefault = vi.fn();
			listeners.overlay({
				kind,
				group,
				getData: () => data,
				preventDefault,
			} as never);
			return preventDefault.mock.calls.length > 0;
		},
		dragOver(nativeEvent: object) {
			const accept = vi.fn();
			listeners.dragOver({ nativeEvent, accept } as never);
			return accept.mock.calls.length > 0;
		},
	};
}

describe("installPaneGroupDropRules", () => {
	it("locks every group, including groups added later", () => {
		row = createDockviewGridRow(["a", "b"]);
		installPaneGroupDropRules(row.api);
		row.api.addPanel({
			id: "c",
			component: "test",
			position: { referencePanel: "b", direction: "right" },
		});
		expect(row.api.groups).toHaveLength(3);
		expect(row.api.groups.map((group) => group.api.locked)).toEqual([
			true,
			true,
			true,
		]);
	});

	it("suggests nothing for a pane dragged over its own group", () => {
		const { groups, overlay } = dragEvents();
		const [own, other] = groups;
		const dragged = { groupId: own.id };
		for (const kind of ["content", "tab", "header_space"]) {
			expect(overlay(kind, own, dragged)).toBe(true);
		}
		expect(overlay("content", other, dragged)).toBe(false);
		expect(overlay("edge", own, dragged)).toBe(false);
		expect(overlay("content", undefined, dragged)).toBe(false);
		// Drags from outside Dockview carry no Dockview data.
		expect(overlay("content", own)).toBe(false);
	});

	it("accepts drags from outside Dockview except OS file drags", () => {
		const { dragOver } = dragEvents();
		const drag = (types: string[]) => ({
			type: "dragover",
			dataTransfer: { types },
		});
		expect(dragOver(drag(["application/x-dure-new-pane"]))).toBe(true);
		expect(dragOver({ type: "pointermove" })).toBe(true);
		expect(dragOver(drag(["Files"]))).toBe(false);
	});
});
