import { expect, it } from "vitest";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { servedLogin } from "@/test/loginUsageFixture";
import { catalogUsageGroups } from "./launchCatalogs";
import { filterModels, launchUsage, selectedGroupUsage } from "./launchMenu";

const now = 1_800_000_000;
const group = {
	providerId: "south", label: "South",
	models: ["river-1", "wind-3", "unknown"].map((value) => ({ value, label: value })),
};
it.each([true, false])("reads only the selected group's binding window, first full %s", (first) => {
	const usage = parseLoginUsage(servedLogin("home", {
		capturedAt: now,
		groupWindows: [
			{ group: "River models", window: "5h", usedPercent: first ? 100 : 39, resetsAt: now + 60 },
			{ group: "River models", window: "weekly", usedPercent: first ? 100 : 40, resetsAt: now + 120 },
			{ group: "Wind models", window: "5h", usedPercent: first ? 17 : 100, resetsAt: now + 120 },
		],
		separateLimits: [{ name: "Unrelated", fiveHour: { usedPercent: 100, resetsAt: now + 900 }, weekly: null }],
	}).usage);
	const groups = catalogUsageGroups(group, usage, "Home", now * 1000);
	const selected = (model: string) => selectedGroupUsage(groups, { providerId: group.providerId, model });
	const river = selected("river-1");
	const wind = selected("wind-3");
	const reset = (now + 120) * 1000;
	expect(first ? river : wind).toMatchObject({ accountName: "Home", fullUntilMs: reset });
	expect(first ? wind : river).toMatchObject({ leftPercent: first ? 83 : 60, fullUntilMs: undefined });
	expect(selected("unknown")).toBeUndefined();
	expect(filterModels(groups, "wind-3").map((entry) => entry.quotaGroup)).toEqual(["Wind models"]);
	expect(launchUsage((first ? river : wind)!, reset)).toEqual({ label: "Home" });
	const refreshed = catalogUsageGroups(group, usage, "Home", reset);
	expect(refreshed.every((row) => row.usage?.fullUntilMs === undefined)).toBe(true);
});
