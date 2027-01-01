import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	launchUsage,
	selectedGroupUsage,
	besidePill,
	filterModels,
	launchRows,
	launchGroupKey,
	pillNeedsLine,
	splitQuotaGroups,
	submenuFits,
} from "./launchMenu";

const rows = {
	work: {},
	model: {},
	effort: { beside: "High" },
	account: { beside: "Home" },
	computer: { beside: "Studio" },
	permissions: { beside: "Don't ask" },
};

describe("launch menu presentation", () => {
	it("shows only choices that have an effect on this surface", () => {
		const all = ["work", "model", "effort", "account", "computer", "permissions"];
		expect(launchRows("new", "hard", rows)).toEqual(all);
		expect(launchRows("new", null, rows)).toEqual(all);
		expect(launchRows("new", "auto", rows)).toEqual(["work", "model", "computer", "permissions"]);
		expect(launchRows("new", null, { ...rows, work: undefined })).toEqual(all.slice(1));
		expect(launchRows("new", "easy", { ...rows, reportsTo: {} })).toEqual([...all, "reportsTo"]);
		expect(launchRows("running", null, { ...rows, account: undefined })).toEqual(["model", "effort", "permissions"]);
		expect(launchRows("running", null, rows)).toEqual(["model", "effort", "account", "permissions"]);
		expect(launchRows("settings", null, rows)).toEqual(["model", "effort"]);
	});

	it("orders only the hand-set values beside the pill", () => {
		const visible = launchRows("new", "medium", rows);
		expect(besidePill(visible, rows).map(({ label }) => label)).toEqual([
			t("work.launch.effortOverride", { effort: "High" }), "Home", "Studio", "Don't ask",
		]);
		expect(besidePill(visible, { account: {}, effort: {} })).toEqual([]);
	});

	it("moves the whole pill above the buttons based on the actual space and label", () => {
		expect(pillNeedsLine(320, 216, 168)).toBe(true);
		expect(pillNeedsLine(384, 216, 168)).toBe(false);
		expect(pillNeedsLine(390, 215, 168)).toBe(false);
		expect(pillNeedsLine(390, 250, 168)).toBe(true);
	});

	it("checks both sides of the menu, including in a wide split window", () => {
		expect(submenuFits({ width: 320, left: 290, right: 610 }, 900, 12)).toBe(false);
		expect(submenuFits({ width: 320, left: 350, right: 670 }, 900, 12)).toBe(true);
		expect(submenuFits({ width: 320, left: 8, right: 328 }, 900, 12)).toBe(true);
	});

	it("keeps catalog order, selected login and quota group when searching", () => {
		const groups = ["north", "south"].map((providerId) => ({
			providerId, label: providerId, usage: { accountName: "Home", leftPercent: 64 },
			models: [{ value: "one", label: "First" }, { value: "two", label: "Second" }],
		}));
		const shown = filterModels(groups, "  FIRst ");
		expect(shown.map(({ providerId }) => providerId)).toEqual(["north", "south"]);
		expect(shown[1].models).toEqual([groups[1].models[0]]);
		expect(launchUsage(shown[1].usage!, 0).label).toBe(`Home · ${t("work.launch.left", { percent: 64 })}`);
		expect(launchUsage({ accountName: "Home" }, 0).label).toBe("Home");
		expect(launchUsage({ accountName: "Home", leftPercent: 0 }, 0).label).toContain("0%");
	});

	it("keeps the second quota group's identity through search without borrowing a limit for an unknown model", () => {
		const groups = splitQuotaGroups({
			providerId: "south", label: "South", models: [
				{ value: "river-4", label: "River" }, { value: "wind-3", label: "Breeze" }, { value: "other", label: "Other" },
			],
		}, [
			{ quotaGroup: "River models", usage: { accountName: "Home", leftPercent: 64 } },
			{ quotaGroup: "Wind models", usage: { accountName: "Home", fullUntilMs: 1000 } },
		]);
		expect(new Set(groups.map(launchGroupKey)).size).toBe(3);
		expect(filterModels(groups, "Breeze")).toEqual([groups[1]]);
		expect(filterModels(groups, "Wind models")).toEqual([groups[1]]);
		expect(groups[2].usage).toBeUndefined();
		const usage = (model: string) => selectedGroupUsage(groups, { providerId: "south", model });
		expect(usage("river-4")).toEqual({ accountName: "Home", leftPercent: 64 });
		expect(usage("wind-3")).toEqual({ accountName: "Home", fullUntilMs: 1000 });
		expect(usage("other")).toBeUndefined();
		expect(launchUsage(usage("wind-3")!, 999).until).toBeTruthy();
		expect(launchUsage(usage("wind-3")!, 1000)).toEqual({ label: "Home" });
	});
});
