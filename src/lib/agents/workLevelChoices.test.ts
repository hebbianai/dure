import { expect, it } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { differsFromSuggestion, displayedChoices, editChoice, workChip, workLevelDraftKey, workLevelsForTarget } from "./workLevelChoices";

const supported = { providerId: "north", model: "one", effort: { kind: "fixed", value: "high" } };
const catalog = [{
	providerId: "north",
	label: "North",
	models: [{ value: "one", label: "Cedar", efforts: ["high"] }],
}];

it("matches the target before exposing a document and scopes drafts to its backend and revision", () => {
	const authority = testDureBackendRouteAuthority("server", "1", "studio");
	const view = {
		routeAuthority: authority, revision: 4, levels: {},
		suggestionResult: { suggestions: {}, complete: true, pending: [], unconfirmed: [], failed: [] },
		catalog: { hard: catalog, medium: catalog, easy: catalog },
	};
	expect(workLevelsForTarget("studio", authority, view)).toBe(view);
	expect(workLevelsForTarget("local", authority, view)).toBeUndefined();
	expect(workLevelsForTarget("studio", undefined, view)).toBeUndefined();
	for (const next of [
		testDureBackendRouteAuthority("other", "1", "studio"),
		testDureBackendRouteAuthority("server", "2", "studio"),
		{ ...authority, revision: `sha256:${"b".repeat(64)}` },
		{ ...authority, target: testDureBackendRouteAuthority("server", "1", "other").target },
	]) {
		expect(workLevelsForTarget("studio", next, view)).toBeUndefined();
		expect(workLevelDraftKey({ ...view, routeAuthority: next })).not.toBe(workLevelDraftKey(view));
	}
	expect(workLevelDraftKey({ ...view, revision: 5 })).not.toBe(workLevelDraftKey(view));
});

it("keeps an entirely unavailable list even when this computer has a suggestion", () => {
	const medium = [
		{ ...supported, providerId: "elsewhere" },
		{ ...supported, model: "retired" },
		{ ...supported, effort: { kind: "fixed", value: "future" } },
		{ ...supported, effort: { kind: "adaptive", value: "high", policy: { targets: [1, 3] } } },
	];
	const suggestions = { medium: [supported] };
	const displayed = displayedChoices("medium", { medium }, suggestions);
	expect(displayed).toEqual(medium);
	expect(displayed.every((choice) => workChip(choice, catalog).unavailable)).toBe(true);
	expect(workChip(displayed[0], catalog).label).toBe("one");
	expect(workChip(displayed[3], catalog).effort).toBe("adaptive");
	const edited = editChoice(displayed, 1, supported);
	expect(edited).toEqual([medium[0], supported, medium[2], medium[3]]);
	expect(edited[3]).toBe(medium[3]);
	expect(medium[1].model).toBe("retired");
});

it("offers a reset for a changed provider, changed model or empty override, even with the same effort", () => {
	const suggestions = { easy: [supported] };
	for (const easy of [[], [{ ...supported, providerId: "south" }], [{ ...supported, model: "two" }]]) {
		expect(differsFromSuggestion("easy", { easy }, suggestions)).toBe(true);
	}
	expect(differsFromSuggestion("easy", {}, suggestions)).toBe(false);
	expect(differsFromSuggestion("easy", { easy: [] }, {})).toBe(false);
});

it("retains extensions only on the choice and effort mode they belong to", () => {
	const entry = { ...supported, tag: 4, effort: { ...supported.effort, detail: [1, 2] } };
	const low = { ...supported, effort: { kind: "fixed", value: "low" } };
	expect(editChoice([entry], 0, low)).toStrictEqual([{ ...entry, effort: { ...entry.effort, value: "low" } }]);
	const range = { ...supported, effort: { kind: "auto", low: "low", high: "high" } };
	expect(editChoice([entry], 0, range)).toStrictEqual([{ ...range, tag: 4 }]);
	const other = { ...low, model: "other" };
	expect(editChoice([entry], 0, other)).toStrictEqual([other]);
});
