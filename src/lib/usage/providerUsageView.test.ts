import { afterAll, describe, expect, it } from "vitest";
import { currentLang, setLang, t } from "@/lib/i18n";
import type {
	AccountUsageCheck,
	ClaudeCollectorState,
	ClaudeUsageSnapshot,
	CodexUsageSnapshot,
	UsageRecentReport,
} from "@/lib/ipc";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import { servedLogin, withCodexLogins } from "@/test/loginUsageFixture";
import { usageSurface } from "./providerUsageView";
import type { CodexAccountUsage } from "./usageAccounts";
import type { ProviderUsage } from "./usageMeter";

const NOW = 1_800_000_000;

// Durations and the weekday reset read in English. The case tables below
// build their expected copy while the file loads, so switch now.
const lang = currentLang();
setLang("en");
afterAll(() => setLang(lang));

function usage(over: Partial<ProviderUsage> = {}): ProviderUsage {
	return {
		input: 1_000,
		output: 500,
		cacheRead: 0,
		cacheWrite: 20_000,
		total: 21_500,
		usedPercent: null,
		usedPercentWeekly: null,
		resetsAt: null,
		weeklyResetsAt: null,
		usedPercentCapturedAt: null,
		rateLimits: [],
		...over,
	};
}

function report(over: Partial<UsageRecentReport> = {}): UsageRecentReport {
	return withCodexLogins({
		claude: usage(),
		codex: usage(),
		codexAccounts: [],
		...over,
	});
}

function claude(
	u5: UsageRecentReport,
	options: {
		collector?: ClaudeCollectorState | null;
		account?: { id?: string; dir?: string };
		u24?: UsageRecentReport | null;
	} = {},
) {
	return usageSurface("claude").view({
		u5,
		u24: options.u24 ?? null,
		working: 2,
		nowSec: NOW,
		account: options.account,
		collector: options.collector ?? null,
		language: "en",
	});
}

function claudeCheck(
	over: Partial<ClaudeUsageSnapshot> = {},
): ClaudeUsageSnapshot {
	return {
		credentialId: null,
		capturedAt: NOW - 120,
		attemptedAt: NOW - 60,
		error: null,
		windows: [
			{
				id: "five_hour",
				kind: "fiveHour",
				model: null,
				usedPercent: 12,
				resetsAt: NOW + 3600,
			},
		],
		...over,
	};
}

/** The default login's check and its limits as the report serves them: the
 * check's 5-hour window, read when the check last succeeded. */
function checked(
	over: Partial<ClaudeUsageSnapshot> = {},
): Partial<UsageRecentReport> {
	const check = claudeCheck(over);
	return {
		claudeAccountSnapshots: [check],
		claudeLogins: [
			servedLogin(null, {
				capturedAt: check.capturedAt,
				fiveHour: { usedPercent: 12, resetsAt: NOW + 3600 },
				lastCheck: { checkedAt: check.attemptedAt ?? 0, error: check.error },
			}),
		],
	};
}

const sharedTokens = t("usage.attribution.sharedTokens").replace(
	" %",
	" %",
);

describe("the Claude usage view: notices", () => {
	it.each<[string, UsageRecentReport, ClaudeCollectorState | null, string[]]>([
		[
			"the account usage check measured the limits",
			report(checked()),
			"installed",
			[t("usage.source.checkedAgo", { ago: "2 min" }), sharedTokens],
		],
		[
			"the last check failed and its reading is kept",
			report(checked({ error: "claude_usage_rate_limited" })),
			"installed",
			[
				t("usage.source.accountCheckFailedKeepLast", { ago: "2 min" }),
				sharedTokens,
			],
		],
		[
			"the check waits for the account's next use to renew its login",
			report(checked({ error: "claude_usage_login_expired" })),
			"installed",
			[
				t("usage.account.notCheckedSince", {
					time: momentLabelIn("en", (NOW - 120) * 1000, NOW * 1000),
				}),
				t("usage.account.notCheckedHint"),
				sharedTokens,
			],
		],
		[
			// No account's limits were read: a check's attempt alone does not
			// stand for them, so the collector's latest reading is all there is.
			"the login expired before the check ever read the account",
			report({
				claude: usage({ usedPercent: 30 }),
				claudeAccountSnapshots: [
					claudeCheck({ capturedAt: null, error: "claude_usage_login_expired" }),
				],
				claudeLogins: [
					servedLogin(null, {
						capturedAt: null,
						lastCheck: { checkedAt: NOW - 60, error: "claude_usage_login_expired" },
					}),
				],
			}),
			"installed",
			[t("usage.account.notCheckedYet"), t("usage.account.notCheckedHint"), sharedTokens],
		],
		[
			"the statusLine read the account after the check's expired-login attempt",
			report({
				claudeAccountSnapshots: [
					claudeCheck({ error: "claude_usage_login_expired" }),
				],
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 10,
						fiveHour: { usedPercent: 30, resetsAt: null },
						lastCheck: { checkedAt: NOW - 60, error: "claude_usage_login_expired" },
					}),
				],
			}),
			"installed",
			[
				t("usage.source.statusLineCapturedDetail", { ago: "1 min" }),
				t("usage.status.checkFailed"),
				sharedTokens,
			],
		],
		[
			"the statusLine measured the limit with a capture time",
			report({
				claude: usage({ usedPercent: 30, usedPercentCapturedAt: NOW - 300 }),
			}),
			"installed",
			[
				t("usage.source.statusLineCapturedDetail", { ago: "5 min" }),
				sharedTokens,
			],
		],
		[
			"the statusLine measured the limit without a capture time",
			report({ claude: usage({ usedPercent: 30 }) }),
			"installed",
			[t("usage.source.statusLine"), sharedTokens],
		],
		[
			"a check failed with no reading of its own",
			report({
				claude: usage({ usedPercent: 30 }),
				claudeAccountSnapshots: [
					claudeCheck({ capturedAt: null, error: "claude_usage_unavailable" }),
				],
				claudeLogins: [
					servedLogin(null, {
						capturedAt: null,
						lastCheck: { checkedAt: NOW - 60, error: "claude_usage_unavailable" },
					}),
				],
			}),
			"installed",
			[t("usage.source.statusLine"), t("usage.status.checkFailed"), sharedTokens],
		],
		[
			"a custom statusLine is set",
			report(),
			"foreign",
			[t("usage.collector.foreignStatusLine")],
		],
		[
			"other accounts were measured but not this one",
			report({
				claude: usage({ usedPercent: 40, usedPercentCapturedAt: NOW - 60 }),
				claudeLogins: [
					servedLogin("acc-other", {
						capturedAt: NOW - 60,
						fiveHour: { usedPercent: 40, resetsAt: null },
					}),
				],
			}),
			"installed",
			[t("usage.account.noHistoryYet")],
		],
		[
			"the collector is installed but has not measured yet",
			report(),
			"installed",
			[t("usage.collector.installedNotice")],
		],
		[
			"the collector is not installed",
			report(),
			"not_installed",
			[t("usage.collector.missingPct")],
		],
	])("says one source sentence when %s", (_case, u5, collector, notices) => {
		expect(claude(u5, { collector }).notices).toEqual(notices);
	});

	it("offers the collector install only while it is missing and nothing measured", () => {
		expect(claude(report(), { collector: "not_installed" }).offerCollectorInstall).toBe(true);
		expect(claude(report(), { collector: "installed" }).offerCollectorInstall).toBe(false);
		expect(claude(report(), { collector: null }).offerCollectorInstall).toBe(false);
		expect(
			claude(report({ claude: usage({ usedPercent: 5 }) }), {
				collector: "not_installed",
			}).offerCollectorInstall,
		).toBe(false);
	});
});

describe("the Claude usage view: limits and metrics", () => {
	it("gives each limit row the reset of its own window", () => {
		// Weekly is in the danger band above the 5-hour use, so it drives the
		// ring; the 5-hour row still resets with the 5-hour window.
		const view = claude(
			report({
				claude: usage({
					usedPercent: 40,
					resetsAt: NOW + 2 * 3600,
					usedPercentWeekly: 90,
					weeklyResetsAt: NOW + 3 * 86400,
				}),
			}),
		);
		expect(view.pct).toBe(90);
		expect(view.limits.map(({ id, kind, value }) => ({ id, kind, value }))).toEqual([
			{ id: "claude-5h", kind: "general", value: "40%" },
			{ id: "claude-weekly", kind: "general", value: "90%" },
		]);
		expect(view.limits[0]?.reset).toBe(
			t("usage.reset.standalone", { reset: "2 hr" }),
		);
		expect(view.limits[1]?.reset).toMatch(/^Resets \w+ at /);
	});

	it("adds each model's own weekly window from the account usage check", () => {
		const view = claude(
			report({
				claudeAccountSnapshots: [claudeCheck()],
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 120,
						modelWeekly: [
							{ model: "Fable 5.1", usedPercent: 97, resetsAt: NOW + 86400 + 7200 },
						],
					}),
				],
			}),
		);
		expect(view.pct).toBe(97);
		expect(view.limits).toEqual([
			{
				id: "model:Fable 5.1",
				kind: "model",
				label: `${t("usage.window.weekly")} · Fable 5.1`,
				value: "97%",
				pct: 97,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "1 day 2 hr" }),
			},
		]);
	});

	it("says when each window of an expired login's reading reset, never a share", () => {
		const at = (sec: number) => momentLabelIn("en", sec * 1000, NOW * 1000);
		const expired = claudeCheck({
			capturedAt: NOW - 4 * 86400,
			error: "claude_usage_login_expired",
		});
		const lastCheck = { checkedAt: NOW - 60, error: expired.error };
		const view = claude(
			report({
				claudeAccountSnapshots: [expired],
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 4 * 86400,
						resetWindows: [
							{ kind: "fiveHour", resetAt: NOW - 4 * 86400 + 3600 },
							{ kind: "weekly", resetAt: NOW - 3600 },
							{ kind: "modelWeekly", name: "Fable 5.1", resetAt: NOW - 3600 },
						],
						lastCheck,
					}),
				],
			}),
		);
		expect(view.pct).toBeNull();
		// Once the weekly window reset too, it alone stands for both.
		expect(view.limits).toEqual([
			{
				id: "claude-reset-weekly:1",
				kind: "general",
				label: t("usage.window.weeklyAllModels"),
				value: null,
				pct: null,
				reached: false,
				reset: t("usage.reset.passedStandalone", { time: at(NOW - 3600) }),
			},
			{
				id: "claude-reset-modelWeekly:Fable 5.1",
				kind: "model",
				label: `${t("usage.window.weekly")} · Fable 5.1`,
				value: null,
				pct: null,
				reached: false,
				reset: t("usage.reset.passedStandalone", { time: at(NOW - 3600) }),
			},
		]);
		// A newer reading of the general windows describes them instead.
		const current = claude(
			report({
				claudeAccountSnapshots: [expired],
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 60,
						weekly: { usedPercent: 12, resetsAt: NOW + 86400 },
						lastCheck,
					}),
				],
			}),
		);
		expect(current.limits.map(({ id, value }) => ({ id, value }))).toEqual([
			{ id: "claude-weekly", value: "12%" },
		]);
	});

	it("shows token rows, with the reset beside the day's total, before any limit is measured", () => {
		const view = claude(report({ claude: usage({ resetsAt: NOW + 1800 }) }), {
			u24: report({ claude: usage({ total: 2_400_000 }) }),
		});
		expect(view.limits).toEqual([]);
		expect(view.pct).toBeNull();
		expect(view.metrics).toEqual([
			{ label: t("usage.tokens.fiveHour"), value: "2k" },
			{
				label: t("usage.tokens.last24hWithWorking", { total: "2.4M", n: 2 }),
				value: t("usage.reset.rowValue", { reset: "30 min" }),
				mutedValue: true,
			},
		]);
	});

	it("breaks the tokens down beside measured limits", () => {
		const view = claude(report({ claude: usage({ usedPercent: 10 }) }));
		expect(view.metrics.map((metric) => metric.label)).toEqual([
			t("usage.tokens.fiveHour"),
			t("usage.tokens.breakdownLabel"),
			t("usage.tokens.last24hTotal"),
			t("usage.agents.working"),
		]);
		expect(view.metrics[1]?.value).toBe("1k · 500 · 20k");
	});
});

function codex(
	u5: UsageRecentReport,
	options: { credentialId?: string; u24?: UsageRecentReport | null } = {},
) {
	return usageSurface("codex").view({
		u5,
		u24: options.u24 ?? null,
		working: 1,
		nowSec: NOW,
		account: { id: options.credentialId },
		collector: null,
		language: "en",
	});
}

function codexSnapshot(
	over: Partial<CodexUsageSnapshot> = {},
): CodexUsageSnapshot {
	return {
		credentialId: null,
		capturedAt: NOW - 180,
		attemptedAt: NOW - 60,
		error: null,
		rateLimits: [
			{
				limitId: "codex",
				limitName: null,
				usedPercent: 20,
				usedPercentWeekly: null,
				resetsAt: NOW + 3600,
				weeklyResetsAt: null,
			},
		],
		...over,
	};
}

function codexAccount(over: Partial<CodexAccountUsage>): CodexAccountUsage {
	return {
		credentialId: "acc-a",
		attributed: true,
		observedOnly: false,
		usage: usage({ usedPercent: 10 }),
		...over,
	};
}

describe("the Codex usage view: notices", () => {
	const noneTotal = t("usage.attribution.noneTotal");
	it.each<[string, UsageRecentReport, string | undefined, string[]]>([
		[
			"the App Server measured the limits",
			report({ codexAccountSnapshots: [codexSnapshot()] }),
			undefined,
			[t("usage.source.appServerCaptured", { ago: "3 min" }), noneTotal],
		],
		[
			"the App Server refresh failed and the last reading is kept",
			report({
				codexAccountSnapshots: [codexSnapshot({ error: "codex_usage_unavailable" })],
			}),
			undefined,
			[t("usage.source.appServerFailedKeepLast", { ago: "3 min" }), noneTotal],
		],
		[
			"the check failed with no reading",
			report({
				codexAccountSnapshots: [
					codexSnapshot({ capturedAt: null, error: "codex_usage_unavailable" }),
				],
			}),
			undefined,
			[t("usage.status.checkFailed"), noneTotal],
		],
		[
			"nothing was observed",
			report(),
			undefined,
			[t("usage.status.noneObserved"), noneTotal],
		],
		[
			"the limits come from session records of an attributed account",
			report({ codexAccounts: [codexAccount({})] }),
			"acc-a",
			[t("usage.source.sessionRecord")],
		],
		[
			"the account is known only from reattach observations",
			report({ codexAccounts: [codexAccount({ observedOnly: true })] }),
			"acc-a",
			[t("usage.source.sessionRecord"), t("usage.attribution.observedOnly")],
		],
		[
			"unattributed sessions are left out",
			report({
				codexAccounts: [
					codexAccount({}),
					codexAccount({
						credentialId: null,
						attributed: false,
						usage: usage({ total: 4_000 }),
					}),
				],
			}),
			"acc-a",
			[
				t("usage.source.sessionRecord"),
				t("usage.attribution.unattributedExcluded", { total: "4k" }),
			],
		],
	])("explains the reading when %s", (_case, u5, credentialId, notices) => {
		expect(codex(u5, { credentialId }).notices).toEqual(notices);
	});

	it("says how long ago it was measured in the reader's language", () => {
		setLang("ko");
		try {
			expect(codex(report({ codexAccountSnapshots: [codexSnapshot()] })).notices[0]).toBe(
				t("usage.source.appServerCaptured", { ago: "3분" }),
			);
		} finally {
			setLang("en");
		}
	});

	it("never offers the Claude collector", () => {
		expect(codex(report()).offerCollectorInstall).toBe(false);
	});
});

describe("the Codex usage view: limits", () => {
	it("shows the general budget's 5-hour and weekly windows beside each model's own limit", () => {
		const view = codex(
			report({
				codex: usage({
					usedPercent: 12,
					usedPercentWeekly: 34,
					resetsAt: NOW + 3600,
					weeklyResetsAt: NOW + 86400,
					rateLimits: [
						{
							limitId: "codex_bengalfox",
							limitName: "GPT-5.3-Codex-Spark",
							usedPercent: 77,
							usedPercentWeekly: 81,
							resetsAt: NOW + 7200,
							weeklyResetsAt: NOW + 2 * 86400,
						},
					],
				}),
			}),
		);
		expect(view.pct).toBe(77);
		expect(view.limits).toEqual([
			{
				id: "codex-5h",
				kind: "general",
				label: t("usage.limit.fiveHour"),
				value: "12%",
				pct: 12,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "1 hr" }),
			},
			{
				id: "codex-weekly",
				kind: "general",
				label: t("usage.window.weeklyAllModels"),
				value: "34%",
				pct: 34,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "1 day" }),
			},
			// A model's budget stays one row: its weekly window.
			{
				id: "codex_bengalfox",
				kind: "model",
				label: `${t("usage.window.weekly")} · GPT-5.3-Codex-Spark`,
				value: "81%",
				pct: 81,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "2 days" }),
			},
		]);
	});

	it("shows the 5-hour row alone without a weekly window", () => {
		const view = codex(
			report({ codex: usage({ usedPercent: 12, resetsAt: NOW + 3600 }) }),
		);
		expect(view.limits.map(({ label, value }) => ({ label, value }))).toEqual([
			{ label: t("usage.limit.fiveHour"), value: "12%" },
		]);
	});

	it("marks only a used-up limit as reached", () => {
		const view = codex(
			report({
				codex: usage({
					usedPercent: 100,
					usedPercentWeekly: 99.6,
					rateLimits: [
						{
							limitId: "codex_spark",
							limitName: "Spark",
							usedPercent: 120,
							usedPercentWeekly: null,
							resetsAt: null,
							weeklyResetsAt: null,
						},
					],
				}),
			}),
		);
		expect(view.limits.map(({ id, value, reached }) => ({ id, value, reached }))).toEqual([
			{ id: "codex-5h", value: "100%", reached: true },
			// Rounds to 100% on screen but still has budget left.
			{ id: "codex-weekly", value: "100%", reached: false },
			{ id: "codex_spark", value: "120%", reached: true },
		]);
	});

	it("counts the day's tokens for the active account only", () => {
		const view = codex(report(), {
			credentialId: "acc-a",
			u24: report({
				codex: usage({ total: 9_000_000 }),
				codexAccounts: [codexAccount({ usage: usage({ total: 3_000 }) })],
			}),
		});
		expect(view.metrics).toEqual([
			{ label: t("usage.tokens.last24hTotal"), value: "3k" },
			{ label: t("usage.agents.working"), value: "1" },
		]);
	});
});

describe("the Antigravity usage view", () => {
	const quota = (
		group: string,
		window: string,
		usedPercent: number,
		resetsAt: number | null,
	) => ({ group, window, usedPercent, resetsAt });
	const check = (over: Partial<AccountUsageCheck> = {}): AccountUsageCheck => ({
		credentialId: "acc-g",
		capturedAt: NOW - 120,
		attemptedAt: NOW - 120,
		error: null,
		...over,
	});
	// The quotas, as the backend's reader serves the check's.
	const quotas = servedLogin("acc-g", {
		capturedAt: NOW - 120,
		groupWindows: [
			quota("Gemini Models", "weekly", 72, NOW + 2 * 86_400),
			quota("Gemini Models", "5h", 20, NOW + 3_600),
			quota("Claude and GPT models", "5h", 0, null),
			quota("Claude and GPT models", "weekly", 100, NOW + 86_400),
		],
	});
	const antigravity = (
		snapshots: AccountUsageCheck[],
		account: { id: string } | null = { id: "acc-g" },
		logins = [quotas],
	) =>
		usageSurface("antigravity").view({
			u5: report({
				antigravityAccountSnapshots: snapshots,
				antigravityLogins: logins,
			}),
			u24: null,
			working: 1,
			nowSec: NOW,
			account: account ?? undefined,
			collector: "not_installed",
			language: "en",
		});

	it("draws the fullest quota and lists each group's five hours and week", () => {
		const view = antigravity([check()]);
		expect(view.pct).toBe(100);
		expect(
			view.limits.map(({ label, value, reset, reached }) => [
				label,
				value,
				reset,
				reached,
			]),
		).toEqual([
			["5 hours · Gemini Models", "20%", "Resets in 1 hr", false],
			["Weekly · Gemini Models", "72%", "Resets in 2 days", false],
			["5 hours · Claude and GPT models", "0%", null, false],
			["Weekly · Claude and GPT models", "100%", "Resets in 1 day", true],
		]);
		expect(view.tip.split("\n")).toEqual([
			"Gemini Models 5h — 20% of limit · resets in 1 hr",
			"Gemini Models weekly — 72% of limit · resets in 2 days",
			"Claude and GPT models 5h — 0% of limit",
			"Claude and GPT models weekly — 100% of limit · resets in 1 day",
		]);
		// agy reports no tokens, and nothing needs installing.
		expect(view.metrics).toEqual([
			{ label: t("usage.agents.working"), value: "1" },
		]);
		expect(view.offerCollectorInstall).toBe(false);
	});

	it.each([
		["a reading", check(), [quotas], t("usage.source.checkedAgo", { ago: "2 min" })],
		[
			"a check that failed since",
			check({ attemptedAt: NOW, error: "antigravity_usage_timeout" }),
			[quotas],
			t("usage.source.accountCheckFailedKeepLast", { ago: "2 min" }),
		],
		[
			"a check that never succeeded",
			check({ capturedAt: null, error: "antigravity_usage_timeout" }),
			[],
			t("usage.status.checkFailed"),
		],
		[
			"no check yet",
			check({ credentialId: "acc-other" }),
			[],
			t("usage.status.noneObserved"),
		],
	])("says where the numbers came from after %s", (_, snapshot, logins, notice) => {
		expect(antigravity([snapshot], { id: "acc-g" }, logins).notices).toEqual([notice]);
	});

	it("says that the person's own login is not read instead of borrowing an account's quotas", () => {
		const view = antigravity([check()], null);
		const notice = t("usage.source.defaultLoginNotRead", {
			provider: "Antigravity",
		});
		expect(view).toMatchObject({
			pct: null,
			tip: notice,
			limits: [],
			notices: [notice],
		});
	});
});
