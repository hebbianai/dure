import { describe, expect, it } from "vitest";
import {
	RAIL_VIEWS,
	RAIL_VIEWS_EXPLICIT_VERSION,
	normalizeRailViewMarks,
	railView,
	railViewAvailable,
	railViewOpens,
	railViewPlace,
	railViewRule,
	railViewShownTab,
	withRailViewMark,
} from "@/lib/sidebar/railViews";

const available = { available: true };

function startingRail(mainWindow: boolean) {
	return RAIL_VIEWS.filter(
		(view) =>
			railViewPlace(railViewRule(view, mainWindow), undefined, {
				available: railViewAvailable(view, {
					mode: "pro",
					teamSpace: true,
					mainWindow,
				}),
			}) === "rail",
	).map((view) => view.id);
}

describe("railViewPlace", () => {
	it("starts a rail nobody arranged with Work in the main window and Spaces in a secondary window", () => {
		expect(startingRail(true)).toEqual(["work"]);
		expect(startingRail(false)).toEqual(["spaces"]);
	});

	it("follows the person's explicit mark over the view's rule", () => {
		expect(railViewPlace("start", "hidden", available)).toBe("more");
		expect(railViewPlace("more", "shown", available)).toBe("rail");
		expect(railViewPlace("more", "hidden", available)).toBe("more");
	});

	it("shows a view with something waiting even when unpinned or hidden", () => {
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

describe("where a view can open", () => {
	function view(id: string) {
		const found = railView(id);
		if (!found) throw new Error(`no view ${id}`);
		return found;
	}
	const pro = { mode: "pro", teamSpace: true, mainWindow: true } as const;

	it("folds Automations in Basic and keeps the views without a tier", () => {
		expect(railViewOpens(view("automations"), { ...pro, mode: "basic" })).toBe(false);
		expect(railViewOpens(view("files"), { ...pro, mode: "basic" })).toBe(true);
		expect(railViewOpens(view("automations"), pro)).toBe(true);
	});

	it("opens Channels only while the team space shows", () => {
		expect(railViewOpens(view("channels"), { ...pro, teamSpace: false })).toBe(false);
		expect(railViewOpens(view("channels"), pro)).toBe(true);
	});

	it("keeps Work's icon to the main window while Work opens anywhere", () => {
		const other = { ...pro, mainWindow: false };
		expect(railViewOpens(view("work"), other)).toBe(true);
		expect(railViewAvailable(view("work"), other)).toBe(false);
		expect(railViewAvailable(view("work"), pro)).toBe(true);
	});

	it("names no view for a plugin's tab", () => {
		expect(railView("plugin")).toBeUndefined();
	});

	it("shows Spaces for a saved view that cannot open here, and any other tab as saved", () => {
		expect(railViewShownTab("automations", { ...pro, mode: "basic" })).toBe("spaces");
		expect(railViewShownTab("channels", { ...pro, teamSpace: false })).toBe("spaces");
		expect(railViewShownTab("automations", pro)).toBe("automations");
		expect(railViewShownTab("plugin", { ...pro, mode: "basic" })).toBe("plugin");
	});
});

describe("withRailViewMark", () => {
	it("marks one view and keeps the others", () => {
		expect(withRailViewMark({ files: "shown" }, "work", "hidden")).toEqual({
			files: "shown",
			work: "hidden",
		});
	});
});

describe("normalizeRailViewMarks", () => {
	it("drops legacy auto-shown marks before the explicit rail version and strips retired ssh/recovery/extension marks", () => {
		expect(
			normalizeRailViewMarks(
				{
					work: "shown",
					spaces: "shown",
					files: "hidden",
					ssh: "hidden",
					recovery: "hidden",
					extension: "hidden",
				},
				undefined,
			),
		).toEqual({ files: "hidden" });
		expect(normalizeRailViewMarks(undefined, undefined)).toEqual({});
	});

	it("keeps explicit shown and hidden marks at the explicit version and drops retired or invalid entries", () => {
		expect(
			normalizeRailViewMarks(
				{
					files: "hidden",
					spaces: "shown",
					ssh: "shown",
					recovery: "shown",
					extension: "shown",
					work: "pinned",
					github: 1,
				},
				RAIL_VIEWS_EXPLICIT_VERSION,
			),
		).toEqual({ files: "hidden", spaces: "shown" });
		expect(
			normalizeRailViewMarks(["ssh"], RAIL_VIEWS_EXPLICIT_VERSION),
		).toEqual({});
	});
});
