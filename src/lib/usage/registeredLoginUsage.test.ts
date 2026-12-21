import { describe, expect, it } from "vitest";
import { registeredLoginMeter } from "@/lib/usage/accountUsageMeter";
import { registeredLoginReadings } from "@/lib/usage/registeredLoginUsage";

const NOW_SEC = 1_800_000_000;
const inHours = (hours: number) => (NOW_SEC + hours * 3600) * 1000;

describe("registeredLoginReadings", () => {
	it("reads each observed login by generation, and nothing when none was served", () => {
		expect(registeredLoginReadings({ profiles: [] })).toBe(null);
		const readings = registeredLoginReadings({
			logins: [
				{
					credentialGeneration: "generation-work",
					signedIn: true,
					usage: {
						capturedAtMs: inHours(-1),
						fiveHour: { usedPercent: 40, resetsAtMs: inHours(2), capturedAtMs: 1 },
						weekly: null,
						modelWeekly: [{ model: "Opus", usedPercent: 70, resetsAtMs: null }],
						otherWindows: [{ name: "seven_day_cowork", usedPercent: 5 }],
						groupWindows: [],
						// Only names: anything else is left out.
						quotaGroups: ["Gemini Models", 3, ""],
						resetWindows: [{ kind: "weekly", resetAtMs: inHours(-3) }],
					},
				},
				{ credentialGeneration: "generation-home", signedIn: null, usage: null },
				{ credentialGeneration: "not a generation!", signedIn: true },
			],
		});
		expect([...(readings?.keys() ?? [])]).toEqual([
			"generation-work",
			"generation-home",
		]);
		expect(readings?.get("generation-work")).toEqual({
			signedIn: true,
			usage: {
				capturedAtMs: inHours(-1),
				fiveHour: { usedPercent: 40, resetsAtMs: inHours(2) },
				weekly: null,
				modelWeekly: [{ model: "Opus", usedPercent: 70, resetsAtMs: null }],
				otherWindows: [{ usedPercent: 5, resetsAtMs: null }],
				groupWindows: [],
				quotaGroups: ["Gemini Models"],
				separateLimits: [],
				credits: null,
				resetWindows: [{ kind: "weekly", name: null, resetAtMs: inHours(-3) }],
			},
		});
	});

	it("reads a login an agent found signed out since as signed out", () => {
		const readings = registeredLoginReadings({
			logins: [{ credentialGeneration: "generation-work", signedIn: true }],
			signedOut: [
				{
					profile: { credentialGeneration: "generation-work" },
					signedOutAtMs: 1,
				},
			],
		});
		expect(readings?.get("generation-work")?.signedIn).toBe(false);
	});
});

describe("registeredLoginMeter", () => {
	it("draws a remote login's windows as a local account row draws its own", () => {
		const meter = registeredLoginMeter(
			{
				capturedAtMs: inHours(-1),
				fiveHour: { usedPercent: 40, resetsAtMs: inHours(2) },
				weekly: { usedPercent: 20, resetsAtMs: inHours(50) },
				modelWeekly: [
					{ model: "Opus", usedPercent: 70, resetsAtMs: inHours(30) },
					{ model: "Sonnet", usedPercent: 0, resetsAtMs: inHours(30) },
					{ model: "Haiku", usedPercent: 90, resetsAtMs: inHours(-1) },
				],
				otherWindows: [],
				groupWindows: [],
				quotaGroups: [],
				separateLimits: [],
				credits: null,
				resetWindows: [],
			},
			NOW_SEC,
		);
		expect(meter).toMatchObject({
			pct: 40,
			window: "5h",
			resetLabel: "2h",
			separate: [{ limitName: "Opus", pct: 70, window: "weekly" }],
			unchecked: null,
		});
	});

	it("keeps every group quota as the login's own limit, also at 0%, each group's five hours first", () => {
		const meter = registeredLoginMeter(
			{
				capturedAtMs: null,
				fiveHour: null,
				weekly: null,
				modelWeekly: [],
				otherWindows: [],
				groupWindows: [
					{ group: "Gemini Models", window: "weekly", usedPercent: 30, resetsAtMs: null },
					{ group: "Claude and GPT models", window: "5h", usedPercent: 50, resetsAtMs: null },
					{ group: "Gemini Models", window: "5h", usedPercent: 0, resetsAtMs: null },
					// A window Dure does not know, and one that reset since.
					{ group: "Gemini Models", window: "1d", usedPercent: 90, resetsAtMs: null },
					{ group: "Old Models", window: "5h", usedPercent: 90, resetsAtMs: inHours(-1) },
				],
				quotaGroups: [],
				separateLimits: [],
				credits: null,
				resetWindows: [],
			},
			NOW_SEC,
		);
		expect(meter?.pct).toBe(null);
		// A group's full five hours stops it however much of its week is left.
		expect(meter?.separate.map(({ limitId, pct }) => [limitId, pct])).toEqual([
			["Gemini Models/5h", 0],
			["Gemini Models/weekly", 30],
			["Claude and GPT models/5h", 50],
		]);
	});

	it("says a reset general window has reset while no reading has followed", () => {
		const meter = registeredLoginMeter(
			{
				capturedAtMs: inHours(-6),
				fiveHour: { usedPercent: 95, resetsAtMs: inHours(-1) },
				weekly: null,
				modelWeekly: [],
				otherWindows: [],
				groupWindows: [],
				quotaGroups: [],
				separateLimits: [],
				credits: null,
				resetWindows: [{ kind: "fiveHour", name: null, resetAtMs: inHours(-1) }],
			},
			NOW_SEC,
		);
		expect(meter).toMatchObject({
			pct: null,
			resetWindows: [{ general: true, window: "5h", resetAt: NOW_SEC - 3600 }],
		});
	});

	it("has no meter for a login nothing describes", () => {
		expect(registeredLoginMeter(null, NOW_SEC)).toBe(null);
	});
});
