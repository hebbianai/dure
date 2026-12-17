import { describe, expect, it } from "vitest";
import { workColumnInView, workColumnWhole } from "@/lib/work/workColumnScroll";

describe("a Work column along the detail's sideways scroll", () => {
	const view = { start: 400, size: 500 };

	it("is whole when both its edges are in view, a rounded pixel aside", () => {
		expect(workColumnWhole(view, { start: 400, size: 500 })).toBe(true);
		expect(workColumnWhole(view, { start: 399.5, size: 501 })).toBe(true);
		expect(workColumnWhole(view, { start: 380, size: 352 })).toBe(false);
		expect(workColumnWhole(view, { start: 700, size: 352 })).toBe(false);
	});

	it("leaves the view where it is when the column is whole", () => {
		expect(workColumnInView(view, { start: 450, size: 352 })).toBe(400);
	});

	it("moves the view as little as brings the column in", () => {
		// Cut at the view's end: its end comes to the view's end.
		expect(workColumnInView(view, { start: 704, size: 352 })).toBe(556);
		// Cut at the view's start: its start comes to the view's start.
		expect(workColumnInView(view, { start: 352, size: 352 })).toBe(352);
	});

	it("shows a column wider than the view from its start", () => {
		expect(workColumnInView(view, { start: 300, size: 640 })).toBe(300);
		expect(workColumnInView(view, { start: 600, size: 640 })).toBe(600);
	});
});
