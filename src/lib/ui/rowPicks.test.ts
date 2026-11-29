import { describe, expect, it } from "vitest";
import {
	type PickRunLine,
	pickedRowSurface,
	pickedRuns,
	type RowPicks,
	rowAnchorAfterClick,
	rowClickOf,
	rowKeysAfterClick,
	rowPicksAfterClick,
	rowPicksTargets,
	rowPicksWithin,
} from "@/lib/ui/rowPicks";

const order = ["a", "b", "c", "d", "e"];
const none = { metaKey: false, ctrlKey: false, shiftKey: false };
const picks = (keys: string[], anchor: string | null): RowPicks => ({
	keys: new Set(keys),
	anchor,
});
const sorted = (keys: ReadonlySet<string>) => [...keys].sort();

describe("rowClickOf", () => {
	it("toggles with Cmd or Ctrl, even with Shift held", () => {
		for (const modifiers of [
			{ ...none, metaKey: true },
			{ ...none, ctrlKey: true },
			{ ...none, metaKey: true, shiftKey: true },
		]) {
			expect(rowClickOf(modifiers, null, order)).toBe("toggle");
		}
	});

	it("ranges with Shift only from an anchor on screen", () => {
		const shift = { ...none, shiftKey: true };
		expect(rowClickOf(shift, "b", order)).toBe("range");
		expect(rowClickOf(shift, null, order)).toBe("plain");
		expect(rowClickOf(shift, "folded", order)).toBe("plain");
	});

	it("is plain without a modifier", () => {
		expect(rowClickOf(none, "a", order)).toBe("plain");
	});
});

describe("rowPicksAfterClick", () => {
	it("picks none on a plain click and anchors there", () => {
		const next = rowPicksAfterClick(
			picks(["a", "b"], "a"),
			"d",
			"plain",
			order,
		);
		expect(sorted(next.keys)).toEqual([]);
		expect(next.anchor).toBe("d");
	});

	it("adds or removes one row on a toggle and anchors there", () => {
		const added = rowPicksAfterClick(picks(["a"], "a"), "c", "toggle", order);
		expect(sorted(added.keys)).toEqual(["a", "c"]);
		expect(added.anchor).toBe("c");
		const removed = rowPicksAfterClick(added, "a", "toggle", order);
		expect(sorted(removed.keys)).toEqual(["c"]);
		expect(removed.anchor).toBe("a");
	});

	it("takes every row from the anchor in either direction and keeps the anchor", () => {
		const down = rowPicksAfterClick(picks(["e"], "b"), "d", "range", order);
		expect(sorted(down.keys)).toEqual(["b", "c", "d"]);
		expect(down.anchor).toBe("b");
		const up = rowPicksAfterClick(down, "a", "range", order);
		expect(sorted(up.keys)).toEqual(["a", "b"]);
		expect(up.anchor).toBe("b");
	});

	it("leaves the picks alone for a range to a row off screen", () => {
		const before = picks(["a"], "b");
		expect(rowPicksAfterClick(before, "gone", "range", order)).toBe(before);
	});
});

describe("rowPicksWithin", () => {
	it("drops the picked rows no longer on screen", () => {
		expect(sorted(rowPicksWithin(new Set(["a", "gone", "c"]), order))).toEqual([
			"a",
			"c",
		]);
	});

	it("returns the same set when every picked row is on screen", () => {
		const keys = new Set(["a", "c"]);
		expect(rowPicksWithin(keys, order)).toBe(keys);
	});
});

describe("rowPicksTargets", () => {
	it("acts on every picked row from a picked row, on one row from any other", () => {
		const keys = new Set(["a", "c"]);
		expect(rowPicksTargets(keys, "c")).toBe(keys);
		expect(sorted(rowPicksTargets(keys, "b"))).toEqual(["b"]);
	});
});

describe("pickedRuns", () => {
	const row = (key: string, level = 0): PickRunLine => ({ key, level });
	const runsOf = (lines: readonly PickRunLine[], keys: string[]) =>
		Object.fromEntries(pickedRuns(lines, new Set(keys)));

	it("makes rows picked one after the other one run, and a lone pick alone", () => {
		const lines = ["a", "b", "c", "d", "e"].map((key) => row(key));
		expect(runsOf(lines, ["a", "b", "c", "e"])).toEqual({
			a: "first",
			b: "middle",
			c: "last",
			e: "alone",
		});
	});

	it("ends a run at a line between rows and at a change of indent", () => {
		const lines = [
			row("a"),
			null,
			row("b"),
			row("c"),
			row("d", 1),
			row("e", 1),
		];
		expect(runsOf(lines, ["a", "b", "c", "d", "e"])).toEqual({
			a: "alone",
			b: "first",
			c: "last",
			d: "first",
			e: "last",
		});
	});

	it("leaves rows nobody picked out", () => {
		expect(runsOf([row("a"), row("b")], [])).toEqual({});
	});
});

describe("pickedRowSurface", () => {
	it("rounds a run's outer corners and draws no hairline inside it", () => {
		expect(pickedRowSurface("alone")).toContain("inset-ring-1");
		expect(pickedRowSurface("first")).toContain("rounded-b-none");
		expect(pickedRowSurface("middle")).toContain("rounded-none");
		expect(pickedRowSurface("last")).toContain("rounded-t-none");
		for (const run of ["first", "middle", "last"] as const) {
			expect(pickedRowSurface(run)).not.toContain("inset-ring-1");
		}
		expect(pickedRowSurface("first")).not.toContain("inset_0_-1px_0");
		expect(pickedRowSurface("last")).not.toContain("inset_0_1px_0");
	});
});

describe("rowKeysAfterClick and rowAnchorAfterClick", () => {
	it("build the picks a click leaves, one step at a time", () => {
		const keys = new Set(["a"]);
		expect([...rowKeysAfterClick(keys, "a", "c", "toggle", order)]).toEqual([
			"a",
			"c",
		]);
		expect(rowAnchorAfterClick("a", "c", "toggle")).toBe("c");
		expect(rowAnchorAfterClick("a", "c", "range")).toBe("a");
		expect(rowKeysAfterClick(keys, "a", "gone", "range", order)).toBe(keys);
	});
});
