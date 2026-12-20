import { describe, expect, it } from "vitest";
import {
	GITHUB_PLUGIN_VIEW_KEY,
	RAIL_VIEWS,
	normalizeRailViewMarks,
	railViewMarksKeptForContent,
	railViewPlace,
	withRailViewMark,
} from "@/lib/sidebar/railViews";

const available = { available: true };

function startingRail(content: Partial<Record<string, boolean>> = {}) {
	return RAIL_VIEWS.filter(
		(view) =>
			railViewPlace(view.rule, undefined, {
				available: true,
				content: content[view.id],
			}) === "rail",
	).map((view) => view.id);
}

describe("railViewPlace", () => {
	it("starts a rail nobody arranged with Work, Spaces, Files and Source Control", () => {
		expect(startingRail()).toEqual(["work", "spaces", "files", "github"]);
	});

	it("adds a view with its first item, in the list's order and never by use", () => {
		expect(startingRail({ ssh: true, automations: true })).toEqual([
			"work",
			"spaces",
			"files",
			"ssh",
			"github",
			"automations",
		]);
	});

	it("keeps Sessions in More whatever it holds", () => {
		expect(railViewPlace("more", undefined, { available: true, content: true })).toBe(
			"more",
		);
	});

	it("follows the person's mark over the view's rule", () => {
		expect(railViewPlace("start", "hidden", available)).toBe("more");
		expect(railViewPlace("more", "shown", available)).toBe("rail");
		expect(railViewPlace("content", "shown", { available: true, content: false })).toBe(
			"rail",
		);
	});

	it("shows a view with something waiting even when the person hid it", () => {
		expect(railViewPlace("start", "hidden", { available: true, waiting: true })).toBe(
			"rail",
		);
		expect(railViewPlace("more", undefined, { available: true, waiting: true })).toBe(
			"rail",
		);
	});

	it("lists a view that cannot open nowhere, marks and counts included", () => {
		expect(
			railViewPlace("start", "shown", { available: false, waiting: true }),
		).toBe("none");
	});
});

describe("railViewMarksKeptForContent", () => {
	it("keeps a view the first time it is seen with something in it", () => {
		expect(railViewMarksKeptForContent({}, ["ssh"])).toEqual({ ssh: "shown" });
	});

	it("leaves a hidden view hidden and changes nothing already marked", () => {
		expect(
			railViewMarksKeptForContent({ ssh: "hidden", tag: "shown" }, ["ssh", "tag"]),
		).toBeUndefined();
	});
});

describe("withRailViewMark", () => {
	it("marks one view and keeps the others", () => {
		expect(withRailViewMark({ ssh: "shown" }, "work", "hidden")).toEqual({
			ssh: "shown",
			work: "hidden",
		});
	});
});

describe("normalizeRailViewMarks", () => {
	it("keeps every icon an install saved before the rail had marks", () => {
		const marks = normalizeRailViewMarks(undefined, true);
		for (const view of RAIL_VIEWS) expect(marks[view.id]).toBe("shown");
		// The bundled GitHub view, which that rail showed without asking.
		expect(marks[GITHUB_PLUGIN_VIEW_KEY]).toBe("shown");
	});

	it("reads saved marks and drops what is not a mark", () => {
		expect(
			normalizeRailViewMarks(
				{ ssh: "hidden", tag: "shown", work: "pinned", files: 1 },
				false,
			),
		).toEqual({ ssh: "hidden", tag: "shown" });
		expect(normalizeRailViewMarks(["ssh"], false)).toEqual({});
	});
});
