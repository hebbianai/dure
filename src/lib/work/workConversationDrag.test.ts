import { describe, expect, it } from "vitest";
import {
	carryWorkConversation,
	DRAG_SCROLL_EDGE_PX,
	dragEdgeScrollSpeed,
	droppedWorkConversation,
	isWorkConversationDrag,
	pinnedDropTarget,
	workDropPlace,
} from "./workConversationDrag";

/** What a drag holds, as the page reads it. */
function carried() {
	const data = new Map<string, string>();
	return {
		effectAllowed: "uninitialized" as DataTransfer["effectAllowed"],
		get types() {
			return [...data.keys()];
		},
		setData: (type: string, value: string) => void data.set(type, value),
		getData: (type: string) => data.get(type) ?? "",
	};
}

const hover = (dataTransfer: unknown) => ({ type: "dragover", dataTransfer: dataTransfer as DataTransfer });

describe("a row of the Work list dragged to open beside (#2651)", () => {
	it("carries the row's key, and says what it is while it hovers", () => {
		const drag = carried();
		carryWorkConversation(drag, "local\nagent-1");
		expect(drag.effectAllowed).toBe("move");
		expect(isWorkConversationDrag(hover(drag))).toBe(true);
		expect(droppedWorkConversation(drag)).toBe("local\nagent-1");
	});

	it("takes nothing else for a row: files, a pane, text", () => {
		const other = carried();
		other.setData("text/plain", "local\nagent-1");
		other.setData("Files", "");
		expect(isWorkConversationDrag(hover(other))).toBe(false);
		expect(droppedWorkConversation(other)).toBeUndefined();
		expect(droppedWorkConversation(null)).toBeUndefined();
	});

	it("opens before the first conversation whose middle is right of the drop", () => {
		const two = [
			{ start: 0, size: 400 },
			{ start: 400, size: 400 },
		];
		expect(workDropPlace(10, two)).toBe(0);
		expect(workDropPlace(199, two)).toBe(0);
		expect(workDropPlace(200, two)).toBe(1);
		expect(workDropPlace(599, two)).toBe(1);
		expect(workDropPlace(600, two)).toBe(2);
		expect(workDropPlace(5000, two)).toBe(2);
	});

	it("opens in the only place where nothing is open", () => {
		expect(workDropPlace(300, [])).toBe(0);
	});

	it("keeps the place once the mark made room for itself there", () => {
		// Two of 400 share 800; with the mark between them, three share it.
		const before = [
			{ start: 0, size: 400 },
			{ start: 400, size: 400 },
		];
		const x = 350;
		expect(workDropPlace(x, before)).toBe(1);
		const around = [
			{ start: 0, size: 267 },
			{ start: 533, size: 267 },
		];
		expect(workDropPlace(x, around)).toBe(1);
	});
});

describe("dragging rows into or within the Pinned group (#5685)", () => {
	const rows = [
		{ key: "local\na", top: 100, height: 40 },
		{ key: "local\nb", top: 141, height: 40 },
		{ key: "local\nc", top: 182, height: 40 },
	];

	it("anchors before/after visible neighbors and skips no-op self-adjacent slots", () => {
		// Dragging C (index 2): top half of A -> before A; between A and B -> before B; adjacent to C -> null.
		expect(pinnedDropTarget(110, rows, "local\nc", true)).toEqual({
			anchorKey: "local\na",
			position: "before",
			slot: 0,
		});
		expect(pinnedDropTarget(150, rows, "local\nc", true)).toEqual({
			anchorKey: "local\nb",
			position: "before",
			slot: 1,
		});
		expect(pinnedDropTarget(170, rows, "local\nc", true)).toBeNull();
		expect(pinnedDropTarget(210, rows, "local\nc", true)).toBeNull();

		// Dragging A (index 0): adjacent to A -> null; below B's midpoint -> after B; below C -> after C.
		expect(pinnedDropTarget(110, rows, "local\na", true)).toBeNull();
		expect(pinnedDropTarget(150, rows, "local\na", true)).toBeNull();
		expect(pinnedDropTarget(170, rows, "local\na", true)).toEqual({
			anchorKey: "local\nb",
			position: "after",
			slot: 2,
		});
		expect(pinnedDropTarget(230, rows, "local\na", true)).toEqual({
			anchorKey: "local\nc",
			position: "after",
			slot: 3,
		});
	});

	it("places an unpinned agent at any slot and ignores rows that cannot be pinned", () => {
		expect(pinnedDropTarget(90, rows, "local\nu", true)).toEqual({
			anchorKey: "local\na",
			position: "before",
			slot: 0,
		});
		expect(pinnedDropTarget(150, rows, "local\nu", true)).toEqual({
			anchorKey: "local\nb",
			position: "before",
			slot: 1,
		});
		expect(pinnedDropTarget(250, rows, "local\nu", true)).toEqual({
			anchorKey: "local\nc",
			position: "after",
			slot: 3,
		});
		expect(pinnedDropTarget(150, rows, "local\nu", false)).toBeNull();
		expect(pinnedDropTarget(150, [], "local\nu", true)).toBeNull();
		expect(pinnedDropTarget(Number.NaN, rows, "local\nu", true)).toBeNull();
	});

	it("computes smooth edge auto-scroll speed only near scrollable viewport edges", () => {
		const base = {
			top: 100,
			bottom: 500,
			scrollTop: 80,
			scrollHeight: 1000,
			clientHeight: 400,
		};
		expect(dragEdgeScrollSpeed({ ...base, clientY: 300 })).toBe(0);
		expect(dragEdgeScrollSpeed({ ...base, clientY: 100 + DRAG_SCROLL_EDGE_PX })).toBe(0);
		const slowUp = dragEdgeScrollSpeed({ ...base, clientY: 100 + DRAG_SCROLL_EDGE_PX - 5 });
		const fastUp = dragEdgeScrollSpeed({ ...base, clientY: 100 });
		expect(slowUp).toBeLessThan(0);
		expect(fastUp).toBeLessThan(slowUp);

		const slowDown = dragEdgeScrollSpeed({ ...base, clientY: 500 - DRAG_SCROLL_EDGE_PX + 5 });
		const fastDown = dragEdgeScrollSpeed({ ...base, clientY: 500 });
		expect(slowDown).toBeGreaterThan(0);
		expect(fastDown).toBeGreaterThan(slowDown);

		// Stops at scroll boundaries or when content fits without scrolling.
		expect(dragEdgeScrollSpeed({ ...base, scrollTop: 0, clientY: 105 })).toBe(0);
		expect(dragEdgeScrollSpeed({ ...base, scrollTop: 600, clientY: 495 })).toBe(0);
		expect(dragEdgeScrollSpeed({ ...base, scrollHeight: 400, clientY: 495 })).toBe(0);
	});
});
