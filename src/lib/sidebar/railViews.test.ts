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
	const host = { teamSpace: true, mainWindow: true } as const;

	it("opens Automations and Files with or without Teams", () => {
		expect(railViewOpens(view("automations"), { ...host, teamSpace: false })).toBe(true);
		expect(railViewOpens(view("files"), { ...host, teamSpace: false })).toBe(true);
		expect(railViewOpens(view("automations"), host)).toBe(true);
	});

	it("opens Channels only while the team space shows", () => {
		expect(railViewOpens(view("channels"), { ...host, teamSpace: false })).toBe(false);
		expect(railViewOpens(view("channels"), host)).toBe(true);
	});

	it("keeps Work's icon to the main window while Work opens anywhere", () => {
		const other = { ...host, mainWindow: false };
		expect(railViewOpens(view("work"), other)).toBe(true);
		expect(railViewAvailable(view("work"), other)).toBe(false);
		expect(railViewAvailable(view("work"), host)).toBe(true);
	});

	it("names no view for a plugin's tab", () => {
		expect(railView("plugin")).toBeUndefined();
	});

	it("shows Spaces for a saved view that cannot open here, and any other tab as saved", () => {
		expect(railViewShownTab("automations", { ...host, teamSpace: false })).toBe("automations");
		expect(railViewShownTab("channels", { ...host, teamSpace: false })).toBe("spaces");
		expect(railViewShownTab("automations", host)).toBe("automations");
		expect(railViewShownTab("plugin", { ...host, teamSpace: false })).toBe("plugin");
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
