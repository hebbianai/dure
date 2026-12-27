import { describe, expect, it } from "vitest";
import type { AccountLoginUsage, UsageRecentReport } from "@/lib/ipc";
import {
	claudeAccountMeter,
	codexAccountMeter,
	groupRoom,
	providerAccountMeter,
	providerAccountWeeklyUse,
	separateLimitSummary,
	supportsProviderAccountMeter,
	withCodexCheck,
} from "@/lib/usage/accountUsageMeter";
import { accountMenuLimit } from "@/lib/usage/accountMenuLimit";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import type { CodexAccountUsage } from "@/lib/usage/usageAccounts";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import {
	type CodexCheck,
	codexLogin,
	servedLogin,
} from "@/test/loginUsageFixture";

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
	): UsageRecentReport => ({
		claude: usage(0),
		codex: usage(0),
		codexAccounts: [],
		claudeLogins,
	});
	const codexReport = (
		codexAccounts: CodexAccountUsage[],
		checks: CodexCheck[],
	): UsageRecentReport => ({
		claude: usage(0),
		codex: usage(0),
		codexAccounts,
		codexLogins: checks.map(codexLogin),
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
            servedLogin(null, { capturedAt: nowSec, weekly: { usedPercent: 12, resetsAt: nowSec + 100 } }),
            servedLogin("work", { capturedAt: nowSec, weekly: { usedPercent: 42, resetsAt: nowSec + 100 } }),
        ]);
        expect(providerAccountWeeklyUse("claude", report, undefined, nowSec)).toBe(12);
        expect(providerAccountWeeklyUse("claude", report, "work", nowSec)).toBe(42);
        expect(providerAccountWeeklyUse("claude", report, "missing", nowSec)).toBeNull();
        expect(providerAccountWeeklyUse("claude", report, "work", nowSec + 100)).toBeNull();
    });
	it("draws a Claude account's limits as the report serves them, by its ID alone", () => {
		const report = claudeReport([
			servedLogin("acc-b", {
				capturedAt: nowSec,
				fiveHour: { usedPercent: 90, resetsAt: nowSec + 3_600 },
			}),
			servedLogin("acc-a", {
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
		const lastCheck = { checkedAt: nowSec - 30, error: "claude_usage_login_expired" };
		const fableReset = {
			kind: "modelWeekly" as const,
			name: "Fable 5.1",
			resetAt: nowSec - 3_600,
		};
		const meter = claudeAccountMeter(
			claudeReport(
				[
					servedLogin("acc-a", {
						capturedAt: nowSec - 6 * 86_400,
						source: "check",
						resetWindows: [
							{ kind: "fiveHour", resetAt: nowSec - 5 * 86_400 },
							{ kind: "weekly", resetAt: nowSec - 3_600 },
							fableReset,
						],
						lastCheck,
					}),
				],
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
				claudeReport([servedLogin("acc-a", { capturedAt: null, lastCheck })]),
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
					servedLogin("acc-a", {
						capturedAt: nowSec - 60,
						source: "statusLine",
						fiveHour: { usedPercent: 55, resetsAt: nowSec + 1_800 },
						resetWindows: [fableReset],
						lastCheck,
					}),
				],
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
		const checks: CodexCheck[] = [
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
		const report = codexReport(
			[codexBucket("acct-a", { ...usage(10), usedPercent: 77 })],
			checks,
		);
		const meter = codexAccountMeter(report, "acct-a", nowSec);
		expect(meter).toEqual({
			pct: 18,
			window: "weekly",
			resetLabel: "3d",
			separate: [],
			resetWindows: [],
			unchecked: null,
		});
		expect(codexAccountMeter(report, "acct-b", nowSec)).toBeNull();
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
			codexReport(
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
			),
			"acct-a",
			nowSec,
		);
		expect(meter?.pct).toBe(5);
		expect(meter?.separate).toEqual([
			{
				limitId: "separate:0",
				limitName: "Model spark",
				pct: 12,
				window: "5h",
				resetLabel: "10m",
				weeklyPct: null,
				weeklyResetLabel: null,
			},
		]);
	});

	it("keeps the session logs' tokens under the limits the check last read", () => {
		const login = parseLoginUsage(
			servedLogin("cx", {
				capturedAt: 100,
				fiveHour: { usedPercent: 42, resetsAt: 300 },
				weekly: { usedPercent: 55, resetsAt: 400 },
			}).usage,
		);
		const merged = withCodexCheck({ ...usage(30), usedPercent: 9 }, login, 110);
		expect(merged).toMatchObject({
			total: 30,
			usedPercent: 42,
			usedPercentWeekly: 55,
			resetsAt: 300,
			weeklyResetsAt: 400,
		});
		// Without a check, or once every window it read has reset, the
		// session logs' reading is the account's.
		expect(withCodexCheck({ ...usage(30), usedPercent: 9 }, null, 110).usedPercent).toBe(9);
		expect(
			withCodexCheck({ ...usage(30), usedPercent: 9 }, login, 500).usedPercent,
		).toBe(9);
	});

	it("does not present a logged general limit as part of a check that read only a model's", () => {
		const login = parseLoginUsage(
			servedLogin("cx", {
				capturedAt: 100,
				separateLimits: [
					{
						name: "Model",
						fiveHour: { usedPercent: 12, resetsAt: 300 },
						weekly: null,
					},
				],
			}).usage,
		);
		const merged = withCodexCheck({ ...usage(0), usedPercent: 77 }, login, 110);
		expect(merged.usedPercent).toBeNull();
		expect(merged.rateLimits).toEqual([
			{
				limitId: "separate:0",
				limitName: "Model",
				usedPercent: 12,
				usedPercentWeekly: null,
				resetsAt: 300,
				weeklyResetsAt: null,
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
					codexLogins: [],
				},
				undefined,
				undefined,
				nowSec,
			),
		).toBeNull();
	});

	describe("Antigravity", () => {
		const quota = (
			group: string,
			window: string,
			usedPercent: number,
			resetsAt: number | null,
		) => ({ group, window, usedPercent, resetsAt });
		const report = (logins: AccountLoginUsage[]) => ({
			claude: usage(0),
			codex: usage(0),
			codexAccounts: [],
			antigravityLogins: logins,
		});
		const snapshot = servedLogin("acc-g", {
			capturedAt: nowSec - 60,
			groupWindows: [
				quota("Gemini Models", "weekly", 40, nowSec + 3 * 86_400),
				quota("Gemini Models", "5h", 20, nowSec + 3_600),
				quota("Claude and GPT models", "weekly", 0, null),
				quota("Claude and GPT models", "5h", 0, null),
				// Reset since the reading, and a window Dure does not know.
				quota("Old Models", "5h", 90, nowSec - 1),
				quota("Other Models", "monthly", 50, nowSec + 3_600),
			],
		});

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

		it.each([
			["one group is full and one has room", 100, 52, "Gemini Models", 52, "some"],
			["both groups are full", 100, 100, "Gemini Models", 100, "none"],
			["the roomier group is named second", 8, 90, "Claude and GPT models", 8, "all"],
		])(
			"sums the login up by the group with the most room when %s",
			(_, claude, gemini, group, pct, room) => {
				const meter = providerAccountMeter(
					"antigravity",
					report([
						servedLogin("acc-g", {
							capturedAt: nowSec,
							groupWindows: [
								quota("Gemini Models", "5h", 2, nowSec + 3_600),
								quota("Gemini Models", "weekly", gemini, nowSec + 86_400),
								quota("Claude and GPT models", "5h", claude, nowSec + 3_600),
								quota("Claude and GPT models", "weekly", 5, nowSec + 86_400),
							],
						}),
					]),
					"acc-g",
					undefined,
					nowSec,
				);
				expect(meter && separateLimitSummary(meter)).toMatchObject({
					group,
					pct,
				});
				expect(meter && groupRoom(meter)).toBe(room);
			},
		);

		it("does not call a login full while a group's windows reset unread", () => {
			const summary = (claude: number) => {
				const meter = providerAccountMeter(
					"antigravity",
					report([
						servedLogin("acc-g", {
							capturedAt: nowSec - 7_200,
							groupWindows: [
								quota("Gemini Models", "5h", 40, nowSec - 60),
								quota("Claude and GPT models", "weekly", claude, nowSec + 86_400),
							],
						}),
					]),
					"acc-g",
					undefined,
					nowSec,
				);
				return meter && separateLimitSummary(meter);
			};
			expect(summary(100)).toBeNull();
			expect(summary(60)).toMatchObject({ pct: 60 });
		});

		it("names a full group once in the account menu, also without a summary", () => {
			const meter = providerAccountMeter(
				"antigravity",
				report([
					servedLogin("acc-g", {
						capturedAt: nowSec - 7_200,
						groupWindows: [
							quota("Gemini Models", "5h", 40, nowSec - 60),
							quota("Claude and GPT models", "weekly", 100, nowSec + 86_400),
						],
					}),
				]),
				"acc-g",
				undefined,
				nowSec,
				"claude-opus-5-6",
			);
			expect(meter?.full).toBeDefined();
			const lines = accountMenuLimit(meter, nowSec)?.lines ?? [];
			expect(lines).toHaveLength(1);
			expect(lines[0].warning).toBeDefined();
		});

		it("holds a group by the full window that resets last", () => {
			const meter = providerAccountMeter(
				"antigravity",
				report([
					servedLogin("acc-g", {
						capturedAt: nowSec,
						groupWindows: [
							quota("Gemini Models", "5h", 100, nowSec + 3_600),
							quota("Gemini Models", "weekly", 100, nowSec + 3 * 86_400),
						],
					}),
				]),
				"acc-g",
				undefined,
				nowSec,
			);
			expect(meter && separateLimitSummary(meter)).toMatchObject({
				window: "weekly",
				pct: 100,
			});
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
