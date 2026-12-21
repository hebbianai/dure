import { describe, expect, it } from "vitest";
import type {
	AntigravityUsageSnapshot,
	ClaudeUsageSnapshot,
	ClaudeUsageWindow,
	CodexUsageSnapshot,
} from "@/lib/ipc";
import {
	claudeAccountMeter,
	codexAccountMeter,
	providerAccountMeter,
	providerAccountWeeklyUse,
	supportsProviderAccountMeter,
} from "@/lib/usage/accountUsageMeter";
import type {
	ClaudeAccountRateLimit,
	CodexAccountUsage,
} from "@/lib/usage/usageAccounts";
import type { ProviderUsage } from "@/lib/usage/usageMeter";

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
			claudeAccounts: [],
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
			providerAccountWeeklyUse("codex", report, undefined, undefined, 1000),
		).toBe(12);
		expect(
			providerAccountWeeklyUse("codex", report, "work", undefined, 1000),
		).toBe(42);
		expect(
			providerAccountWeeklyUse("codex", report, "missing", undefined, 1000),
		).toBeNull();
		expect(
			providerAccountWeeklyUse("codex", report, "work", undefined, 2000),
		).toBeNull();
	});
	const nowSec = 1_000;

	it("selects the observed Claude window and reset for the exact profile", () => {
		const accounts: ClaudeAccountRateLimit[] = [
			{
				profileKey: "claude-work",
				usedPercent: null,
				usedPercentWeekly: 42,
				resetsAt: null,
				weeklyResetsAt: nowSec + 7_200,
				usedPercentCapturedAt: nowSec,
			},
		];
		expect(
			claudeAccountMeter(
				accounts,
				undefined,
				"work",
				"/accounts/claude-work",
				nowSec,
			),
		).toEqual({
			pct: 42,
			window: "weekly",
			resetLabel: "2h",
			separate: [],
			resetWindows: [],
			unchecked: null,
		});
		expect(
			claudeAccountMeter([], [], "other", "/accounts/other", nowSec),
		).toBeNull();
	});

	const window = (
		id: string,
		kind: ClaudeUsageWindow["kind"],
		usedPercent: number,
		resetsAt: number | null,
		model: string | null = null,
	): ClaudeUsageWindow => ({ id, kind, model, usedPercent, resetsAt });
	const claudeCheck = (
		credentialId: string | null,
		capturedAt: number,
		error: string | null = null,
	): ClaudeUsageSnapshot => ({
		credentialId,
		capturedAt,
		attemptedAt: capturedAt + 5,
		error,
		windows: [
			window("five_hour", "fiveHour", 20, nowSec + 3_600),
			window("seven_day", "weekly", 40, nowSec + 3 * 86_400),
			window("seven_day_fable_5_1", "modelWeekly", 100, nowSec + 93_600, "Fable 5.1"),
			window("seven_day_opus", "modelWeekly", 0, null, "Opus"),
			window("seven_day_sonnet", "modelWeekly", 64, nowSec - 1, "Sonnet"),
			window("seven_day_lantern", "other", 7, nowSec + 2 * 86_400),
		],
	});
	const statusLine = (capturedAt: number): ClaudeAccountRateLimit[] => [
		{
			profileKey: "claude-work",
			usedPercent: 55,
			usedPercentWeekly: 30,
			resetsAt: nowSec + 1_800,
			weeklyResetsAt: nowSec + 86_400,
			usedPercentCapturedAt: capturedAt,
		},
	];
	const fable = {
		limitId: "seven_day_fable_5_1",
		limitName: "Fable 5.1",
		pct: 100,
		window: "weekly",
		resetLabel: "1d 2h",
		weeklyPct: 100,
		weeklyResetLabel: "1d 2h",
	};
	// A window Dure does not know carries no name to show.
	const lantern = {
		limitId: "seven_day_lantern",
		limitName: null,
		pct: 7,
		window: null,
		resetLabel: "2d",
		weeklyPct: null,
		weeklyResetLabel: null,
	};
	// Sonnet's window was in use when the check read it and has reset since.
	const sonnetReset = {
		id: "seven_day_sonnet",
		general: false,
		name: "Sonnet",
		window: "weekly",
		resetAt: nowSec - 1,
	};

	it("reads a Claude account's check by its ID with each model's own window in use", () => {
		// The check is newer than the statusLine reading, so it gives the
		// general windows. A model window at 0% is not listed; one that has
		// reset since the capture says when, without a share.
		const meter = claudeAccountMeter(
			statusLine(nowSec - 600),
			[claudeCheck("acc-b", nowSec), claudeCheck("acc-a", nowSec - 60)],
			"acc-a",
			"/accounts/claude-work",
			nowSec,
		);
		expect(meter).toEqual({
			pct: 20,
			window: "5h",
			resetLabel: "1h",
			separate: [fable, lantern],
			resetWindows: [sonnetReset],
			unchecked: null,
		});
		// An account the check has not read and no statusLine saw has none.
		expect(
			claudeAccountMeter(
				statusLine(nowSec - 600),
				[claudeCheck("acc-b", nowSec)],
				"acc-a",
				"/accounts/other",
				nowSec,
			),
		).toBeNull();
	});

	it("takes a newer statusLine reading for Claude's general windows and keeps the check's model windows", () => {
		// The statusLine read the account after the check's failed attempt,
		// so it was used since and the check reads it again.
		const meter = claudeAccountMeter(
			statusLine(nowSec - 10),
			[claudeCheck("acc-a", nowSec - 600, "claude_usage_login_expired")],
			"acc-a",
			"/accounts/claude-work",
			nowSec,
		);
		expect(meter).toEqual({
			pct: 55,
			window: "5h",
			resetLabel: "30m",
			separate: [fable, lantern],
			resetWindows: [sonnetReset],
			unchecked: null,
		});
	});

	it("says when each window reset, never a share, once an expired login's reading has passed its resets", () => {
		const reading = (capturedAt: number | null): ClaudeUsageSnapshot => ({
			credentialId: "acc-a",
			capturedAt,
			attemptedAt: nowSec - 30,
			error: "claude_usage_login_expired",
			windows: [
				window("five_hour", "fiveHour", 70, nowSec - 5 * 86_400),
				window("seven_day", "weekly", 90, nowSec - 3_600),
				window("seven_day_fable_5_1", "modelWeekly", 100, nowSec - 3_600, "Fable 5.1"),
				window("seven_day_opus", "modelWeekly", 0, nowSec - 3_600, "Opus"),
				window("weekly_all", "other", 12, nowSec - 3_600),
			],
		});
		const meter = claudeAccountMeter(
			undefined,
			[reading(nowSec - 6 * 86_400)],
			"acc-a",
			"/accounts/claude-work",
			nowSec,
		);
		// No current window is left: the row names the weekly reset over
		// the 5-hour one, and each separate window that was in use. The
		// server's weekly_all row is the weekly window it already reported.
		expect(meter).toEqual({
			pct: null,
			window: null,
			resetLabel: null,
			separate: [],
			resetWindows: [
				{ id: "seven_day", general: true, name: null, window: "weekly", resetAt: nowSec - 3_600 },
				{ id: "seven_day_fable_5_1", general: false, name: "Fable 5.1", window: "weekly", resetAt: nowSec - 3_600 },
			],
			unchecked: { since: nowSec - 6 * 86_400 },
		});
		// A login that expired before the check ever read it.
		expect(
			claudeAccountMeter(undefined, [reading(null)], "acc-a", undefined, nowSec),
		).toEqual({
			pct: null,
			window: null,
			resetLabel: null,
			separate: [],
			resetWindows: [],
			unchecked: { since: null },
		});
		// A current general window from the statusLine leaves no general
		// reset line, and the note keeps the newer reading's time.
		const fresher = claudeAccountMeter(
			statusLine(nowSec - 60),
			[reading(nowSec - 6 * 86_400)],
			"acc-a",
			"/accounts/claude-work",
			nowSec,
		);
		expect(fresher?.pct).toBe(55);
		expect(fresher?.resetWindows.map((reset) => reset.id)).toEqual([
			"seven_day_fable_5_1",
		]);
		expect(fresher?.unchecked).toEqual({ since: nowSec - 60 });
	});

	it("keeps a failed Claude check's last reading when no statusLine reading is newer", () => {
		const meter = claudeAccountMeter(
			undefined,
			[claudeCheck(null, nowSec - 60, "claude_usage_rate_limited")],
			undefined,
			undefined,
			nowSec,
		);
		expect(meter?.pct).toBe(20);
		expect(meter?.separate.map((limit) => limit.limitId)).toEqual([
			"seven_day_fable_5_1",
			"seven_day_lantern",
		]);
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
					claudeAccounts: [],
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
			claudeAccounts: [],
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
