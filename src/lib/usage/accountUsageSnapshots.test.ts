import { describe, expect, it } from "vitest";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import { claudeLogin } from "@/test/claudeLoginUsageFixture";
import {
	accountLoginUsage,
	applyCodexSnapshot,
	accountSnapshotForCredential,
	accountSnapshotFreshness,
	type ResetWindow,
	shownResetWindows,
	uncheckedUsage,
} from "./accountUsageSnapshots";

const EMPTY_USAGE: ProviderUsage = {
	input: 10,
	output: 20,
	cacheRead: 0,
	cacheWrite: 0,
	total: 30,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	usedPercentCapturedAt: null,
	rateLimits: [],
};

describe("accountUsageSnapshots", () => {
	it("keeps token accounting while applying the last successful limits", () => {
		const usage = applyCodexSnapshot(EMPTY_USAGE, {
			credentialId: "cx",
			capturedAt: 100,
			attemptedAt: 200,
			error: "codex_usage_unavailable",
			rateLimits: [
				{
					limitId: "codex",
					limitName: null,
					usedPercent: 42,
					usedPercentWeekly: 55,
					resetsAt: 300,
					weeklyResetsAt: 400,
				},
			],
		});
		expect(usage.total).toBe(30);
		expect(usage.usedPercent).toBe(42);
		expect(usage.usedPercentCapturedAt).toBe(100);
		expect(
			accountSnapshotFreshness(
				{
					credentialId: "cx",
					capturedAt: 100,
					attemptedAt: 200,
					error: "codex_usage_unavailable",
				},
				110,
			),
		).toBe("stale");
	});

	it("does not present a logged general limit as part of a model-only snapshot", () => {
		const usage = applyCodexSnapshot(
			{ ...EMPTY_USAGE, usedPercent: 77 },
			{
				credentialId: "cx",
				capturedAt: 100,
				attemptedAt: 100,
				error: null,
				rateLimits: [
					{
						limitId: "codex-model",
						limitName: "Model",
						usedPercent: 12,
						usedPercentWeekly: null,
						resetsAt: 300,
						weeklyResetsAt: null,
					},
				],
			},
		);
		expect(usage.usedPercent).toBeNull();
		expect(usage.rateLimits[0]?.limitId).toBe("codex-model");
	});

	it("matches the implicit default credential without guessing another account", () => {
		const snapshots = [
			{
				credentialId: null,
				capturedAt: 1,
				attemptedAt: 1,
				error: null,
				rateLimits: [],
			},
			{
				credentialId: "cx",
				capturedAt: 2,
				attemptedAt: 2,
				error: null,
				rateLimits: [],
			},
		];
		expect(accountSnapshotForCredential(snapshots, undefined)?.capturedAt).toBe(
			1,
		);
		expect(accountSnapshotForCredential(snapshots, "missing")).toBeUndefined();
	});

	it("finds an account's limits by its credential, the default login by none, and parses them", () => {
		const logins = [
			claudeLogin("acc-work", {
				capturedAt: 100,
				fiveHour: { usedPercent: 40, resetsAt: 2_000 },
			}),
			claudeLogin(null, { capturedAt: 90 }),
			{ credentialId: "acc-unread", usage: null },
		];
		expect(accountLoginUsage(logins, "acc-work")?.fiveHour).toEqual({
			usedPercent: 40,
			resetsAtMs: 2_000_000,
		});
		expect(accountLoginUsage(logins, undefined)?.capturedAtMs).toBe(90_000);
		// Nothing read, an account the report does not list, or no report.
		expect(accountLoginUsage(logins, "acc-unread")).toBeNull();
		expect(accountLoginUsage(logins, "acc-missing")).toBeNull();
		expect(accountLoginUsage(undefined, "acc-work")).toBeNull();
	});

	it("lists a general reset only while that window has no current reading, the weekly alone once both reset", () => {
		const reset = (id: string, general: boolean, window: ResetWindow["window"]): ResetWindow => ({
			id,
			general,
			name: general ? null : id,
			window,
			resetAt: 1,
		});
		const fiveHour = reset("five_hour", true, "5h");
		const weekly = reset("seven_day", true, "weekly");
		const fable = reset("seven_day_fable", false, "weekly");
		const ids = (current: { fiveHour: boolean; weekly: boolean }) =>
			shownResetWindows([fiveHour, weekly, fable], current).map(({ id }) => id);
		expect(ids({ fiveHour: false, weekly: false })).toEqual(["seven_day", "seven_day_fable"]);
		expect(ids({ fiveHour: false, weekly: true })).toEqual(["five_hour", "seven_day_fable"]);
		expect(ids({ fiveHour: true, weekly: false })).toEqual(["seven_day", "seven_day_fable"]);
		expect(ids({ fiveHour: true, weekly: true })).toEqual(["seven_day_fable"]);
		expect(
			shownResetWindows([fiveHour], { fiveHour: false, weekly: false }).map(({ id }) => id),
		).toEqual(["five_hour"]);
	});

	it("waits for the account's next use only while its login has expired and nothing read it since", () => {
		const check = (error: string | null) => ({
			credentialId: "acc",
			capturedAt: 10,
			attemptedAt: 100,
			error,
		});
		expect(uncheckedUsage(check("claude_usage_login_expired"), 10)).toEqual({ since: 10 });
		expect(uncheckedUsage(check("claude_usage_login_expired"), null)).toEqual({ since: null });
		// A reading after the failed attempt: the account was used since.
		expect(uncheckedUsage(check("claude_usage_login_expired"), 101)).toBeNull();
		// Other failures are retried on the check's own schedule.
		expect(uncheckedUsage(check("claude_usage_rate_limited"), 10)).toBeNull();
		expect(uncheckedUsage(check(null), 10)).toBeNull();
		expect(uncheckedUsage(undefined, 10)).toBeNull();
	});
});
