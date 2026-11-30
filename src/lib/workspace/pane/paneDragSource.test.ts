// @vitest-environment jsdom

import type { DockviewApi } from "dockview-react";
import { afterEach, describe, expect, it, vi } from "vitest";

const tearOut = vi.hoisted(() => ({ arm: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "source-window" }),
}));
vi.mock("@/lib/workspace/pane/paneTearOut", () => ({
	armPaneTearOut: tearOut.arm,
}));

import { getDragState, setDragState } from "./paneDragState";
import { installPaneDragSource } from "./paneDragSource";
import {
	PANE_TRANSFER_MIME,
	parsePaneTransferPayload,
} from "./paneWindowTransfer";

class TestDragEvent extends MouseEvent {
	readonly dataTransfer = {
		data: new Map<string, string>([["text/plain", ""]]),
		clearData(type: string) {
			this.data.delete(type);
		},
		setData(type: string, value: string) {
			this.data.set(type, value);
		},
	};
}

afterEach(() => {
	vi.unstubAllGlobals();
	setDragState(null);
	tearOut.arm.mockClear();
});

function dragSource() {
	let willDrag: ((event: unknown) => void) | undefined;
	const saveLayout = vi.fn();
	installPaneDragSource(
		{
			onWillDragPanel: (listener: (event: unknown) => void) => {
				willDrag = listener;
				return { dispose() {} };
			},
		} as unknown as DockviewApi,
		{ desktopId: "space", saveLayout },
	);
	return {
		saveLayout,
		drag: (panelId: string, nativeEvent: Event) =>
			willDrag?.({ panel: { id: panelId }, nativeEvent }),
	};
}

describe("installPaneDragSource", () => {
	it("saves the layout and publishes the pane's transfer before the pointer leaves", () => {
		vi.stubGlobal("DragEvent", TestDragEvent);
		const { saveLayout, drag } = dragSource();
		const event = new TestDragEvent("dragstart");
		drag("pane", event);

		expect(saveLayout).toHaveBeenCalledOnce();
		const { data } = event.dataTransfer;
		expect(data.has("text/plain")).toBe(false);
		const transfer = parsePaneTransferPayload(data.get(PANE_TRANSFER_MIME)!);
		expect(transfer).toMatchObject({
			panelId: "pane",
			fromDesktopId: "space",
			sourceWindowLabel: "source-window",
		});
		expect(getDragState()).toEqual({ panelId: "pane", fromDesktopId: "space" });
		expect(tearOut.arm).toHaveBeenCalledWith(transfer);
	});

	it("still arms tear-out when the drag carries no data transfer", () => {
		vi.stubGlobal("DragEvent", TestDragEvent);
		const { drag } = dragSource();
		drag("pane", new MouseEvent("mousedown"));
		expect(getDragState()).toEqual({ panelId: "pane", fromDesktopId: "space" });
		expect(tearOut.arm).toHaveBeenCalledOnce();
	});
});
