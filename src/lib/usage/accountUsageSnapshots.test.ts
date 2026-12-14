import { describe, expect, it } from "vitest";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import type { ClaudeUsageSnapshot } from "@/lib/ipc";
import {
	applyClaudeSnapshot,
	applyCodexSnapshot,
	claudeCheckIsNewer,
	claudeSeparateMeters,
	accountSnapshotForCredential,
	accountSnapshotFreshness,
	claudeResetWindows,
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

	describe("Claude", () => {
		const check = (
			capturedAt: number | null,
			windows: ClaudeUsageSnapshot["windows"],
		): ClaudeUsageSnapshot => ({
			credentialId: "cl",
			capturedAt,
			attemptedAt: capturedAt ?? 50,
			error: capturedAt == null ? "claude_usage_login_expired" : null,
			windows,
		});
		const statusLine: ProviderUsage = {
			...EMPTY_USAGE,
			usedPercent: 70,
			usedPercentWeekly: 50,
			resetsAt: 1_000,
			weeklyResetsAt: 9_000,
			usedPercentCapturedAt: 100,
		};

		it("lays the check's general windows over the statusLine when it is as new or newer", () => {
			const snapshot = check(100, [
				{ id: "five_hour", kind: "fiveHour", model: null, usedPercent: 12, resetsAt: 2_000 },
				// Reset since the capture: no longer current use.
				{ id: "seven_day", kind: "weekly", model: null, usedPercent: 90, resetsAt: 150 },
			]);
			expect(claudeCheckIsNewer(snapshot, 100)).toBe(true);
			const usage = applyClaudeSnapshot(statusLine, snapshot, 200);
			expect(usage).toEqual({
				...statusLine,
				usedPercent: 12,
				resetsAt: 2_000,
				usedPercentWeekly: null,
				weeklyResetsAt: null,
			});
			expect(usage.total).toBe(30);
		});

		it("keeps a newer statusLine reading and a check that never succeeded out", () => {
			const windows: ClaudeUsageSnapshot["windows"] = [
				{ id: "five_hour", kind: "fiveHour", model: null, usedPercent: 1, resetsAt: 2_000 },
			];
			expect(applyClaudeSnapshot(statusLine, check(99, windows), 200)).toBe(
				statusLine,
			);
			expect(applyClaudeSnapshot(statusLine, check(null, windows), 200)).toBe(
				statusLine,
			);
			expect(claudeSeparateMeters(check(null, windows), 200)).toEqual([]);
		});

		it("lists each model's own weekly window, then windows Dure does not know, by name", () => {
			const meters = claudeSeparateMeters(
				check(100, [
					{ id: "five_hour", kind: "fiveHour", model: null, usedPercent: 12, resetsAt: 2_000 },
					{ id: "seven_day_fable_5_1", kind: "modelWeekly", model: "Fable 5.1", usedPercent: 100, resetsAt: 3_800 },
					{ id: "seven_day_opus", kind: "modelWeekly", model: "Opus", usedPercent: 0, resetsAt: null },
					{ id: "seven_day_lantern", kind: "other", model: null, usedPercent: 7, resetsAt: 150 },
				]),
				200,
			);
			expect(meters).toEqual([
				{
					limitId: "seven_day_fable_5_1",
					limitName: "Fable 5.1",
					pct: 100,
					window: "weekly",
					resetLabel: "1h",
					weeklyPct: 100,
					weeklyResetLabel: "1h",
				},
				{
					limitId: "seven_day_opus",
					limitName: "Opus",
					pct: 0,
					window: "weekly",
					resetLabel: null,
					weeklyPct: 0,
					weeklyResetLabel: null,
				},
			]);
		});
	});

	it("reads the server's weekly_all and session rows as the windows over every model, once", () => {
		const row = (id: string, kind: "fiveHour" | "weekly" | "other", usedPercent: number) => ({
			id,
			kind,
			model: null,
			usedPercent,
			resetsAt: 500,
		});
		const check = (windows: ClaudeUsageSnapshot["windows"]): ClaudeUsageSnapshot => ({
			credentialId: "acc",
			capturedAt: 100,
			attemptedAt: 100,
			error: null,
			windows,
		});
		// Beside the response's own report, the rows repeat it: never a
		// separate limit, never a raw name.
		const both = check([
			row("five_hour", "fiveHour", 20),
			row("seven_day", "weekly", 40),
			row("session", "other", 21),
			row("weekly_all", "other", 41),
			row("seven_day_lantern", "other", 3),
		]);
		expect(claudeSeparateMeters(both, 200).map(({ limitId }) => limitId)).toEqual([
			"seven_day_lantern",
		]);
		const reported = applyClaudeSnapshot(EMPTY_USAGE, both, 200);
		expect([reported.usedPercent, reported.usedPercentWeekly]).toEqual([20, 40]);
		// Alone, a row gives the window over every model.
		const rowsOnly = applyClaudeSnapshot(
			EMPTY_USAGE,
			check([row("session", "other", 21), row("weekly_all", "other", 41)]),
			200,
		);
		expect([rowsOnly.usedPercent, rowsOnly.usedPercentWeekly]).toEqual([21, 41]);
		// A name that is an Object property is no meter kind.
		expect(
			claudeSeparateMeters(check([row("constructor", "other", 5)]), 200).map(
				({ limitId }) => limitId,
			),
		).toEqual(["constructor"]);
	});

	it("lists the windows of the last reading that reset since, a separate one only when it was in use", () => {
		const snapshot = (capturedAt: number | null): ClaudeUsageSnapshot => ({
			credentialId: "acc",
			capturedAt,
			attemptedAt: 100,
			error: "claude_usage_login_expired",
			windows: [
				{ id: "five_hour", kind: "fiveHour", model: null, usedPercent: 0, resetsAt: 50 },
				{ id: "seven_day", kind: "weekly", model: null, usedPercent: 10, resetsAt: 200 },
				{ id: "seven_day_opus", kind: "modelWeekly", model: "Opus", usedPercent: 0, resetsAt: 50 },
				{ id: "seven_day_fable", kind: "modelWeekly", model: "Fable", usedPercent: 5, resetsAt: 100 },
				{ id: "weekly_all", kind: "other", model: null, usedPercent: 5, resetsAt: null },
			],
		});
		expect(claudeResetWindows(snapshot(10), 100, 10)).toEqual([
			{ id: "five_hour", general: true, name: null, window: "5h", resetAt: 50 },
			{ id: "seven_day_fable", general: false, name: "Fable", window: "weekly", resetAt: 100 },
		]);
		// A newer reading of the general windows describes them instead.
		expect(claudeResetWindows(snapshot(10), 100, 20).map(({ id }) => id)).toEqual([
			"seven_day_fable",
		]);
		// Without a reading there is nothing to have reset.
		expect(claudeResetWindows(snapshot(null), 100, null)).toEqual([]);
		expect(claudeResetWindows(undefined, 100, null)).toEqual([]);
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
