import { describe, expect, it } from "vitest";
import {
	carryWorkConversation,
	droppedWorkConversation,
	isWorkConversationDrag,
	workDragScroll,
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

	it("scrolls the open ones toward the edge the drag is held near, and nowhere else", () => {
		const view = { start: 300, size: 1000 };
		expect(workDragScroll(1290, view)).toBeGreaterThan(0);
		expect(workDragScroll(1259, view)).toBe(0);
		expect(workDragScroll(800, view)).toBe(0);
		expect(workDragScroll(340, view)).toBe(0);
		expect(workDragScroll(339, view)).toBeLessThan(0);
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
