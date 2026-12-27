import { describe, expect, it } from "vitest";
import {
	type PickRunLine,
	pickedRowSurface,
	pickedRuns,
	type RowAt,
	rowAnchorAfterClick,
	rowClickOf,
	rowKeysAfterClick,
	rowPicksTargets,
	rowPicksWithin,
} from "@/lib/ui/rowPicks";

const order = ["a", "b", "c", "d", "e"];
const none = { metaKey: false, ctrlKey: false, shiftKey: false };
const at = (key: string, place?: number): RowAt =>
	place === undefined ? { key } : { key, at: place };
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
		expect(rowClickOf(shift, at("b"), order)).toBe("range");
		expect(rowClickOf(shift, null, order)).toBe("plain");
		expect(rowClickOf(shift, at("folded"), order)).toBe("plain");
	});

	it("is plain without a modifier", () => {
		expect(rowClickOf(none, at("a"), order)).toBe("plain");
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
		expect([
			...rowKeysAfterClick(keys, at("a"), at("c"), "toggle", order),
		]).toEqual(["a", "c"]);
		expect(rowAnchorAfterClick(at("a"), at("c"), "toggle")).toEqual(at("c"));
		expect(rowAnchorAfterClick(at("a"), at("c"), "range")).toEqual(at("a"));
		expect(rowKeysAfterClick(keys, at("a"), at("gone"), "range", order)).toBe(
			keys,
		);
	});
});
