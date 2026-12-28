import { describe, expect, it } from "vitest";
import { registeredLoginMeter } from "@/lib/usage/accountUsageMeter";
import {
	parseLoginUsage,
	registeredLoginReadings,
} from "@/lib/usage/registeredLoginUsage";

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
						source: "statusLine",
						fiveHour: { usedPercent: 40, resetsAtMs: inHours(2), capturedAtMs: 1 },
						weekly: null,
						modelWeekly: [{ model: "Opus", usedPercent: 70, resetsAtMs: null }],
						otherWindows: [{ name: "seven_day_cowork", usedPercent: 5 }],
						groupWindows: [],
						// Only names: anything else is left out.
						quotaGroups: ["Gemini Models", 3, ""],
						resetWindows: [{ kind: "weekly", resetAtMs: inHours(-3) }],
						usageResetsAvailable: 2,
						lastCheck: { checkedAtMs: inHours(-2), error: "codex_usage_timeout" },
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
				source: "statusLine",
				fiveHour: { usedPercent: 40, resetsAtMs: inHours(2), capturedAtMs: 1 },
				weekly: null,
				modelWeekly: [{ model: "Opus", usedPercent: 70, resetsAtMs: null }],
				otherWindows: [{ usedPercent: 5, resetsAtMs: null }],
				groupWindows: [],
				quotaGroups: ["Gemini Models"],
				separateLimits: [],
				credits: null,
				resetWindows: [{ kind: "weekly", name: null, resetAtMs: inHours(-3) }],
				usageResetsAvailable: 2,
				lastCheck: { checkedAtMs: inHours(-2), error: "codex_usage_timeout" },
			},
		});
	});

	it("reads which reading the limits are and the latest check only when well formed", () => {
		expect(
			parseLoginUsage({
				capturedAtMs: inHours(-1),
				source: "check",
				usageResetsAvailable: 0,
				lastCheck: { checkedAtMs: inHours(-1), error: null },
			}),
		).toMatchObject({
			source: "check",
			usageResetsAvailable: 0,
			lastCheck: { checkedAtMs: inHours(-1), error: null },
		});
		// A backend from before these were served leaves them out.
		expect(parseLoginUsage({ capturedAtMs: inHours(-1) })).toMatchObject({
			source: null,
			usageResetsAvailable: null,
			lastCheck: null,
		});
		expect(
			parseLoginUsage({
				source: "guess",
				usageResetsAvailable: -1,
				lastCheck: { error: "codex_usage_timeout" },
			}),
		).toMatchObject({ source: null, usageResetsAvailable: null, lastCheck: null });
		for (const count of [1.5, Number.NaN, Infinity, "3"]) {
			expect(parseLoginUsage({ usageResetsAvailable: count })?.usageResetsAvailable).toBe(
				null,
			);
		}
		expect(
			parseLoginUsage({ lastCheck: { checkedAtMs: inHours(-1), error: "" } })
				?.lastCheck,
		).toEqual({ checkedAtMs: inHours(-1), error: null });
	});

	it("reads a login an agent found signed out since as signed out with timestamp and refusal", () => {
		const readings = registeredLoginReadings({
			logins: [
				{
					credentialGeneration: "generation-work",
					signedIn: true,
					usage: {
						lastCheck: {
							checkedAtMs: 5_000,
							error: "claude_usage_not_signed_in",
						},
					},
				},
			],
			signedOut: [
				{
					profile: { credentialGeneration: "generation-work" },
					signedOutAtMs: 1_000,
				},
			],
		});
		expect(readings?.get("generation-work")?.signedIn).toBe(false);
		expect(readings?.get("generation-work")?.signedOut).toEqual({
			sinceMs: 1_000,
			lastSeen: "login_refused",
		});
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
				source: null,
				usageResetsAvailable: null,
				lastCheck: null,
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
				source: null,
				usageResetsAvailable: null,
				lastCheck: null,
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
				source: null,
				usageResetsAvailable: null,
				lastCheck: null,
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

	it("keeps loginExpiresAtMs when signed in and drops it when signed out or invalid", () => {
		const expiresAtMs = (NOW_SEC + 3 * 86_400) * 1000;
		const readings = registeredLoginReadings({
			logins: [
				{
					credentialGeneration: "credential-v2-expiring",
					signedIn: true,
					loginExpiresAtMs: expiresAtMs,
					usage: null,
				},
				{
					credentialGeneration: "credential-v2-out",
					signedIn: false,
					loginExpiresAtMs: expiresAtMs,
					usage: null,
				},
				{
					credentialGeneration: "credential-v2-odd",
					signedIn: true,
					loginExpiresAtMs: "not-a-timestamp",
					usage: null,
				},
			],
		});
		expect(readings?.get("credential-v2-expiring")).toEqual({
			signedIn: true,
			loginExpiresAtMs: expiresAtMs,
			usage: null,
		});
		expect(readings?.get("credential-v2-out")).toEqual({
			signedIn: false,
			usage: null,
		});
		expect(readings?.get("credential-v2-odd")).toEqual({
			signedIn: true,
			usage: null,
		});
	});
});
