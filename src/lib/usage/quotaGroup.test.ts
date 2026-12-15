import { describe, expect, it } from "vitest";
import table from "../../../crates/dure-app/testdata/provider-quota-group-v1.json";
import { exhaustedQuotaGroup, quotaGroupForModel } from "./quotaGroup";

describe("quotaGroupForModel", () => {
	it.each(table.cases)("reads $model's group as the shared table does", (row) => {
		const groups = "groups" in row && row.groups ? row.groups : table.groups;
		expect(quotaGroupForModel(row.model, groups)).toBe(row.group);
	});

	it("has no group for a launch without a model", () => {
		expect(quotaGroupForModel(null, table.groups)).toBeNull();
		expect(quotaGroupForModel(undefined, table.groups)).toBeNull();
	});
});

describe("exhaustedQuotaGroup", () => {
	const bucket = (group: string, window: string, usedPercent: number, resetsAt: number | null) => ({
		id: `${group}-${window}`,
		name: "Quota",
		group,
		window,
		usedPercent,
		resetsAt,
	});
	const snapshot = (buckets: ReturnType<typeof bucket>[]) => ({
		credentialId: "acc",
		capturedAt: 100,
		attemptedAt: 100,
		error: null,
		buckets,
	});

	it("reads the model's group used up until its last full window resets", () => {
		const read = snapshot([
			bucket("Gemini Models", "5h", 100, 2_000),
			bucket("Gemini Models", "weekly", 100, 9_000),
			bucket("Claude and GPT models", "5h", 100, 3_000),
		]);
		expect(exhaustedQuotaGroup(read, "gemini-4-neon", 1_000)).toEqual({
			group: "Gemini Models",
			resetsAt: 9_000,
		});
	});

	it("reads a group stopped by its full five hours while its week has room", () => {
		const read = snapshot([
			bucket("Gemini Models", "5h", 100, 2_000),
			bucket("Gemini Models", "weekly", 40, 9_000),
		]);
		expect(exhaustedQuotaGroup(read, "gemini-4-neon", 1_000)).toEqual({
			group: "Gemini Models",
			resetsAt: 2_000,
		});
		// A full window with no reset time: when the group runs again is not known.
		const unknown = snapshot([
			bucket("Gemini Models", "5h", 100, 2_000),
			bucket("Gemini Models", "weekly", 100, null),
		]);
		expect(exhaustedQuotaGroup(unknown, "gemini-4-neon", 1_000)).toBeNull();
	});

	it("reads nothing for a group with room, a full window with no reset, or an unknown model", () => {
		const room = snapshot([bucket("Gemini Models", "5h", 99, 2_000)]);
		expect(exhaustedQuotaGroup(room, "gemini-4-neon", 1_000)).toBeNull();
		const noReset = snapshot([bucket("Gemini Models", "5h", 100, null)]);
		expect(exhaustedQuotaGroup(noReset, "gemini-4-neon", 1_000)).toBeNull();
		const reset = snapshot([bucket("Gemini Models", "5h", 100, 900)]);
		expect(exhaustedQuotaGroup(reset, "gemini-4-neon", 1_000)).toBeNull();
		const full = snapshot([bucket("Gemini Models", "5h", 100, 2_000)]);
		expect(exhaustedQuotaGroup(full, null, 1_000)).toBeNull();
		expect(exhaustedQuotaGroup(full, "llama-5", 1_000)).toBeNull();
		expect(exhaustedQuotaGroup(undefined, "gemini-4-neon", 1_000)).toBeNull();
	});
});
