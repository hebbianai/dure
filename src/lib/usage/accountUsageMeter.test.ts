import { describe, expect, it } from "vitest";
import type {
	AccountLoginUsage,
	AntigravityUsageSnapshot,
	ClaudeUsageSnapshot,
	CodexUsageSnapshot,
	UsageRecentReport,
} from "@/lib/ipc";
import {
	claudeAccountMeter,
	codexAccountMeter,
	providerAccountMeter,
	providerAccountWeeklyUse,
	supportsProviderAccountMeter,
} from "@/lib/usage/accountUsageMeter";
import type { CodexAccountUsage } from "@/lib/usage/usageAccounts";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import { claudeLogin } from "@/test/claudeLoginUsageFixture";

const usage = (input: number): ProviderUsage => ({
	input,
	output: 0,
	cacheRead: 0,
	cacheWrite: 0,
	total: input,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	usedPercentCapturedAt: null,
	rateLimits: [],
});

const codexBucket = (
	credentialId: string | null,
	value: ProviderUsage,
): CodexAccountUsage => ({
	credentialId,
	attributed: true,
	observedOnly: false,
	usage: value,
});

describe("account usage meters", () => {
	it("shows only the chosen account's unreset week, including the default account", () => {
		const report = {
			claude: usage(0),
			codex: usage(0),
			codexAccounts: [
				codexBucket(null, {
					...usage(0),
					usedPercentWeekly: 12,
					weeklyResetsAt: 2000,
				}),
				codexBucket("work", {
					...usage(0),
					usedPercentWeekly: 42,
					weeklyResetsAt: 2000,
				}),
			],
		};
		expect(
			providerAccountWeeklyUse("codex", report, undefined, 1000),
		).toBe(12);
		expect(
			providerAccountWeeklyUse("codex", report, "work", 1000),
		).toBe(42);
		expect(
			providerAccountWeeklyUse("codex", report, "missing", 1000),
		).toBeNull();
		expect(
			providerAccountWeeklyUse("codex", report, "work", 2000),
		).toBeNull();
	});
	const nowSec = 1_000;

	const claudeReport = (
		claudeLogins: AccountLoginUsage[],
		claudeAccountSnapshots: ClaudeUsageSnapshot[] = [],
	): UsageRecentReport => ({
		claude: usage(0),
		codex: usage(0),
		codexAccounts: [],
		claudeLogins,
		claudeAccountSnapshots,
	});
	const fable = {
		limitId: "model:Fable 5.1",
		limitName: "Fable 5.1",
		pct: 100,
		window: "weekly",
		resetLabel: "1d 2h",
		weeklyPct: 100,
		weeklyResetLabel: "1d 2h",
	};
	// A window Dure does not know carries no name to show.
	const lantern = {
		limitId: "other:0",
		limitName: null,
		pct: 7,
		window: null,
		resetLabel: "2d",
		weeklyPct: null,
		weeklyResetLabel: null,
	};

	it("reads the selected weekly limit from the backend login observation", () => {
        const report = claudeReport([
            claudeLogin(null, { capturedAt: nowSec, weekly: { usedPercent: 12, resetsAt: nowSec + 100 } }),
            claudeLogin("work", { capturedAt: nowSec, weekly: { usedPercent: 42, resetsAt: nowSec + 100 } }),
        ]);
        expect(providerAccountWeeklyUse("claude", report, undefined, nowSec)).toBe(12);
        expect(providerAccountWeeklyUse("claude", report, "work", nowSec)).toBe(42);
        expect(providerAccountWeeklyUse("claude", report, "missing", nowSec)).toBeNull();
        expect(providerAccountWeeklyUse("claude", report, "work", nowSec + 100)).toBeNull();
    });
	it("draws a Claude account's limits as the report serves them, by its ID alone", () => {
		const report = claudeReport([
			claudeLogin("acc-b", {
				capturedAt: nowSec,
				fiveHour: { usedPercent: 90, resetsAt: nowSec + 3_600 },
			}),
			claudeLogin("acc-a", {
				capturedAt: nowSec - 60,
				fiveHour: { usedPercent: 20, resetsAt: nowSec + 3_600 },
				weekly: { usedPercent: 40, resetsAt: nowSec + 3 * 86_400 },
				modelWeekly: [
					{ model: "Fable 5.1", usedPercent: 100, resetsAt: nowSec + 93_600 },
					{ model: "Opus", usedPercent: 0, resetsAt: null },
					// Reset since the report was served: no longer current use.
					{ model: "Haiku", usedPercent: 64, resetsAt: nowSec - 1 },
				],
				otherWindows: [
					{ name: "seven_day_lantern", usedPercent: 7, resetsAt: nowSec + 2 * 86_400 },
				],
				resetWindows: [{ kind: "modelWeekly", name: "Sonnet", resetAt: nowSec - 120 }],
			}),
		]);
		// A model window at 0% is not listed; one that reset since the
		// reading says when, without a share.
		expect(claudeAccountMeter(report, "acc-a", nowSec)).toEqual({
			pct: 20,
			window: "5h",
			resetLabel: "1h",
			separate: [fable, lantern],
			resetWindows: [
				{
					id: "modelWeekly:Sonnet",
					general: false,
					name: "Sonnet",
					window: "weekly",
					resetAt: nowSec - 120,
				},
			],
			unchecked: null,
		});
		// An account nothing describes, the default login among them, has
		// none: it never borrows another account's.
		expect(claudeAccountMeter(report, "acc-x", nowSec)).toBeNull();
		expect(claudeAccountMeter(report, undefined, nowSec)).toBeNull();
		expect(
			claudeAccountMeter(
				claudeReport([{ credentialId: "acc-a", usage: null }]),
				"acc-a",
				nowSec,
			),
		).toBeNull();
	});

	it("says when each window reset, never a share, once an expired login's reading has passed its resets", () => {
		const expired = (capturedAt: number | null): ClaudeUsageSnapshot => ({
			credentialId: "acc-a",
			capturedAt,
			attemptedAt: nowSec - 30,
			error: "claude_usage_login_expired",
			windows: [],
		});
		const lastCheck = { checkedAt: nowSec - 30, error: "claude_usage_login_expired" };
		const fableReset = {
			kind: "modelWeekly" as const,
			name: "Fable 5.1",
			resetAt: nowSec - 3_600,
		};
		const meter = claudeAccountMeter(
			claudeReport(
				[
					claudeLogin("acc-a", {
						capturedAt: nowSec - 6 * 86_400,
						resetWindows: [
							{ kind: "fiveHour", resetAt: nowSec - 5 * 86_400 },
							{ kind: "weekly", resetAt: nowSec - 3_600 },
							fableReset,
						],
						lastCheck,
					}),
				],
				[expired(nowSec - 6 * 86_400)],
			),
			"acc-a",
			nowSec,
		);
		// No current window is left: the row names the weekly reset over
		// the 5-hour one, and each separate window that was in use.
		expect(meter).toEqual({
			pct: null,
			window: null,
			resetLabel: null,
			separate: [],
			resetWindows: [
				{ id: "weekly:1", general: true, name: null, window: "weekly", resetAt: nowSec - 3_600 },
				{ id: "modelWeekly:Fable 5.1", general: false, name: "Fable 5.1", window: "weekly", resetAt: nowSec - 3_600 },
			],
			unchecked: { since: nowSec - 6 * 86_400 },
		});
		// A login that expired before the check ever read it.
		expect(
			claudeAccountMeter(
				claudeReport(
					[claudeLogin("acc-a", { capturedAt: null, lastCheck })],
					[expired(null)],
				),
				"acc-a",
				nowSec,
			),
		).toEqual({
			pct: null,
			window: null,
			resetLabel: null,
			separate: [],
			resetWindows: [],
			unchecked: { since: null },
		});
		// A newer statusLine reading gives the general windows and leaves no
		// general reset line; the note keeps the newer reading's time.
		const fresher = claudeAccountMeter(
			claudeReport(
				[
					claudeLogin("acc-a", {
						capturedAt: nowSec - 60,
						fiveHour: { usedPercent: 55, resetsAt: nowSec + 1_800 },
						resetWindows: [fableReset],
						lastCheck,
					}),
				],
				[expired(nowSec - 6 * 86_400)],
			),
			"acc-a",
			nowSec,
		);
		expect(fresher?.pct).toBe(55);
		expect(fresher?.resetWindows.map((reset) => reset.id)).toEqual([
			"modelWeekly:Fable 5.1",
		]);
		expect(fresher?.unchecked).toEqual({ since: nowSec - 60 });
	});

	it("prefers the exact Codex App Server snapshot over logged limits", () => {
		const snapshots: CodexUsageSnapshot[] = [
			{
				credentialId: "acct-a",
				capturedAt: nowSec,
				attemptedAt: nowSec,
				error: null,
				rateLimits: [
					{
						limitId: "codex",
						limitName: null,
						usedPercent: null,
						usedPercentWeekly: 18,
						resetsAt: null,
						weeklyResetsAt: nowSec + 3 * 86_400,
					},
				],
			},
		];
		const meter = codexAccountMeter(
			[codexBucket("acct-a", { ...usage(10), usedPercent: 77 })],
			snapshots,
			"acct-a",
			nowSec,
		);
		expect(meter).toEqual({
			pct: 18,
			window: "weekly",
			resetLabel: "3d",
			separate: [],
			resetWindows: [],
			unchecked: null,
		});
		expect(codexAccountMeter([], snapshots, "acct-b", nowSec)).toBeNull();
	});

	it("lists a Codex account's separate model limits in use", () => {
		const bucket = (limitId: string, usedPercent: number) => ({
			limitId,
			limitName: limitId === "codex" ? null : `Model ${limitId}`,
			usedPercent,
			usedPercentWeekly: null,
			resetsAt: nowSec + 600,
			weeklyResetsAt: null,
		});
		const meter = codexAccountMeter(
			[],
			[
				{
					credentialId: "acct-a",
					capturedAt: nowSec,
					attemptedAt: nowSec,
					error: null,
					rateLimits: [bucket("codex", 5), bucket("spark", 12), bucket("idle", 0)],
				},
			],
			"acct-a",
			nowSec,
		);
		expect(meter?.pct).toBe(5);
		expect(meter?.separate).toEqual([
			{
				limitId: "spark",
				limitName: "Model spark",
				pct: 12,
				window: "5h",
				resetLabel: "10m",
				weeklyPct: null,
				weeklyResetLabel: null,
			},
		]);
	});

	it("returns no meter when a provider has no usage capability", () => {
		expect(supportsProviderAccountMeter("gemini")).toBe(false);
		expect(
			providerAccountMeter(
				"gemini",
				{
					claude: usage(0),
					codex: usage(0),
					codexAccounts: [],
					codexAccountSnapshots: [],
				},
				undefined,
				undefined,
				nowSec,
			),
		).toBeNull();
	});

	describe("Antigravity", () => {
		const bucket = (
			group: string,
			window: string,
			usedPercent: number,
			resetsAt: number | null,
		) => ({ id: `${group}-${window}`, name: "Quota", group, window, usedPercent, resetsAt });
		const report = (snapshots: AntigravityUsageSnapshot[]) => ({
			claude: usage(0),
			codex: usage(0),
			codexAccounts: [],
			antigravityAccountSnapshots: snapshots,
		});
		const snapshot: AntigravityUsageSnapshot = {
			credentialId: "acc-g",
			capturedAt: nowSec - 60,
			attemptedAt: nowSec - 60,
			error: null,
			buckets: [
				bucket("Gemini Models", "weekly", 40, nowSec + 3 * 86_400),
				bucket("Gemini Models", "5h", 20, nowSec + 3_600),
				bucket("Claude and GPT models", "weekly", 0, null),
				bucket("Claude and GPT models", "5h", 0, null),
				// Reset since the reading, and a window Dure does not know.
				bucket("Old Models", "5h", 90, nowSec - 1),
				bucket("Other Models", "monthly", 50, nowSec + 3_600),
			],
		};

		it("shows each quota of each group of models as its own limit, at 0% too", () => {
			expect(supportsProviderAccountMeter("antigravity")).toBe(true);
			const meter = providerAccountMeter(
				"antigravity",
				report([snapshot]),
				"acc-g",
				undefined,
				nowSec,
			);
			expect(meter).toMatchObject({ pct: null, window: null, resetWindows: [] });
			// Each group's five hours first: a full one stops the group however
			// much of its week is left.
			expect(
				meter?.separate.map(({ limitName, pct, window, weeklyPct }) => ({
					limitName,
					pct,
					window,
					weeklyPct,
				})),
			).toEqual([
				{ limitName: "Gemini Models", pct: 20, window: "5h", weeklyPct: null },
				{ limitName: "Gemini Models", pct: 40, window: "weekly", weeklyPct: 40 },
				{ limitName: "Claude and GPT models", pct: 0, window: "5h", weeklyPct: null },
				{ limitName: "Claude and GPT models", pct: 0, window: "weekly", weeklyPct: 0 },
			]);
		});

		it("has no meter for an account it never checked, nor the person's own login", () => {
			expect(
				providerAccountMeter("antigravity", report([snapshot]), "acc-x", undefined, nowSec),
			).toBeNull();
			expect(
				providerAccountMeter("antigravity", report([snapshot]), undefined, undefined, nowSec),
			).toBeNull();
		});
	});
});
