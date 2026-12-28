import { afterAll, describe, expect, it } from "vitest";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { ClaudeCollectorState, UsageRecentReport } from "@/lib/ipc";
import { momentLabelIn } from "@/lib/ui/clockMoment";
import {
	type CodexCheck,
	codexLogin,
	servedLogin,
} from "@/test/loginUsageFixture";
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
		rateLimits: [],
		...over,
	};
}

function report(over: Partial<UsageRecentReport> = {}): UsageRecentReport {
	return {
		claude: usage(),
		codex: usage(),
		codexAccounts: [],
		...over,
	};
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

/** The default login's limits as the report serves them from its account
 * usage check: the 5-hour window the check read when it last succeeded, two
 * minutes ago, and its latest attempt a minute ago, failed with `error`. */
function checked(error: string | null = null): Partial<UsageRecentReport> {
	return {
		claudeLogins: [
			servedLogin(null, {
				capturedAt: NOW - 120,
				source: "check",
				fiveHour: { usedPercent: 12, resetsAt: NOW + 3600 },
				lastCheck: { checkedAt: NOW - 60, error },
			}),
		],
	};
}

/** The default login's 5-hour window as its statusLine read it at
 * `capturedAt`. */
function statusLine(
	capturedAt: number,
	usedPercent = 30,
): Partial<UsageRecentReport> {
	return {
		claudeLogins: [
			servedLogin(null, {
				capturedAt,
				source: "statusLine",
				fiveHour: { usedPercent, resetsAt: null },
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
			report(checked("claude_usage_rate_limited")),
			"installed",
			[
				t("usage.source.accountCheckFailedKeepLast", { ago: "2 min" }),
				sharedTokens,
			],
		],
		[
			"the check waits for the account's next use to renew its login",
			report(checked("claude_usage_login_expired")),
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
			// stand for them.
			"the login expired before the check ever read the account",
			report({
				claudeLogins: [
					servedLogin(null, {
						capturedAt: null,
						lastCheck: { checkedAt: NOW - 60, error: "claude_usage_login_expired" },
					}),
				],
			}),
			"installed",
			[t("usage.account.notCheckedYet"), t("usage.account.notCheckedHint")],
		],
		[
			"the statusLine read the account after the check's expired-login attempt",
			report({
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 10,
						source: "statusLine",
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
			"the statusLine measured the limit",
			report(statusLine(NOW - 300)),
			"installed",
			[
				t("usage.source.statusLineCapturedDetail", { ago: "5 min" }),
				sharedTokens,
			],
		],
		[
			"the statusLine's reading is ahead of this computer's clock",
			report(statusLine(NOW + 60)),
			"installed",
			[t("usage.source.statusLine"), sharedTokens],
		],
		[
			"a check failed with no reading of its own",
			report({
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 300,
						source: "statusLine",
						fiveHour: { usedPercent: 30, resetsAt: null },
						lastCheck: { checkedAt: NOW - 60, error: "claude_usage_unavailable" },
					}),
				],
			}),
			"installed",
			[
				t("usage.source.statusLineCapturedDetail", { ago: "5 min" }),
				t("usage.status.checkFailed"),
				sharedTokens,
			],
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
			claude(report(statusLine(NOW - 60, 5)), {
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
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 60,
						fiveHour: { usedPercent: 40, resetsAt: NOW + 2 * 3600 },
						weekly: { usedPercent: 90, resetsAt: NOW + 3 * 86400 },
					}),
				],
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
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 120,
						source: "check",
						modelWeekly: [
							{ model: "Fable 5.1", usedPercent: 97, resetsAt: NOW + 86400 + 7200 },
						],
					}),
				],
			}),
		);
		expect(view.pct).toBe(97);
		expect(view.room).toBeUndefined();
		expect(view.limits).toEqual([
			{
				id: "model:Fable 5.1",
				kind: "model",
				label: `${t("usage.window.weekly")} · Fable 5.1`,
				value: "97%",
				pct: 97,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "1 day 2 hr" }),
				resetsIn: "in 1 day",
				group: "Fable 5.1",
				period: t("usage.window.weekly"),
			},
		]);
	});

	it("says when each window of an expired login's reading reset, never a share", () => {
		const at = (sec: number) => momentLabelIn("en", sec * 1000, NOW * 1000);
		const lastCheck = { checkedAt: NOW - 60, error: "claude_usage_login_expired" };
		const view = claude(
			report({
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 4 * 86400,
						source: "check",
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
				resetsIn: null,
				group: null,
				period: null,
			},
			{
				id: "claude-reset-modelWeekly:Fable 5.1",
				kind: "model",
				label: `${t("usage.window.weekly")} · Fable 5.1`,
				value: null,
				pct: null,
				reached: false,
				reset: t("usage.reset.passedStandalone", { time: at(NOW - 3600) }),
				resetsIn: null,
				group: null,
				period: null,
			},
		]);
		// A newer reading of the general windows describes them instead.
		const current = claude(
			report({
				claudeLogins: [
					servedLogin(null, {
						capturedAt: NOW - 60,
						source: "statusLine",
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

	it("shows short token rows before any limit is measured", () => {
		const view = claude(report(), {
			u24: report({ claude: usage({ total: 2_400_000 }) }),
		});
		expect(view.limits).toEqual([]);
		expect(view.pct).toBeNull();
		expect(view.metrics).toEqual([
			{ label: t("usage.tokens.fiveHour"), value: "2k" },
			{ label: t("usage.tokens.last24hWithWorking", { total: "2.4M", n: 2 }) },
		]);
	});

	it("breaks the tokens down beside measured limits", () => {
		const view = claude(report(statusLine(NOW - 60, 10)));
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

function codexCheck(over: Partial<CodexCheck> = {}): CodexCheck {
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
			report({ codexLogins: [codexLogin(codexCheck())] }),
			undefined,
			[t("usage.source.appServerCaptured", { ago: "3 min" }), noneTotal],
		],
		[
			"the App Server refresh failed and the last reading is kept",
			report({
				codexLogins: [
					codexLogin(codexCheck({ error: "codex_usage_unavailable" })),
				],
			}),
			undefined,
			[t("usage.source.appServerFailedKeepLast", { ago: "3 min" }), noneTotal],
		],
		[
			"the check failed with no reading",
			report({
				codexLogins: [
					codexCheck({ capturedAt: null, error: "codex_usage_unavailable" }),
				].map(codexLogin),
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
			expect(codex(report({ codexLogins: [codexLogin(codexCheck())] })).notices[0]).toBe(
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
	it("drops reset session limits while keeping the current Codex windows", () => {
		const view = codex(
			report({
				codexAccounts: [codexAccount({
					usage: usage({
						usedPercent: 100,
						resetsAt: NOW,
						usedPercentWeekly: 34,
						weeklyResetsAt: NOW + 86400,
						rateLimits: [{
							limitId: "codex_bengalfox",
							limitName: "GPT-5.3-Codex-Spark",
							usedPercent: 12,
							resetsAt: NOW + 3600,
							usedPercentWeekly: 100,
							weeklyResetsAt: NOW - 60,
						}],
					}),
				})],
			}),
			{ credentialId: "acc-a" },
		);
		expect(view.limits.map(({ id, pct }) => [id, pct])).toEqual([
			["codex-weekly", 34],
			["codex_bengalfox", 12],
		]);
		expect(view.pct).toBe(34);
	});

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
				resetsIn: "in 1 hr",
				group: null,
				period: null,
			},
			{
				id: "codex-weekly",
				kind: "general",
				label: t("usage.window.weeklyAllModels"),
				value: "34%",
				pct: 34,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "1 day" }),
				resetsIn: "in 1 day",
				group: null,
				period: null,
			},
			// The ring's 77% is the model's five hours, so they have a row.
			{
				id: "codex_bengalfox/5h",
				kind: "model",
				label: `${t("usage.window.fiveHour")} · GPT-5.3-Codex-Spark`,
				value: "77%",
				pct: 77,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "2 hr" }),
				resetsIn: "in 2 hr",
				group: "GPT-5.3-Codex-Spark",
				period: t("usage.window.fiveHour"),
			},
			{
				id: "codex_bengalfox",
				kind: "model",
				label: `${t("usage.window.weekly")} · GPT-5.3-Codex-Spark`,
				value: "81%",
				pct: 81,
				reached: false,
				reset: t("usage.reset.standalone", { reset: "2 days" }),
				resetsIn: "in 2 days",
				group: "GPT-5.3-Codex-Spark",
				period: t("usage.window.weekly"),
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
		expect(view.pct).toBe(120);
		expect(view.room).toBeUndefined();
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
	// An account's quotas as the backend's reader serves its check's: read
	// two minutes ago unless `capturedAt` says the check never read them,
	// and its latest attempt.
	const checked = ({
		credentialId = "acc-g",
		capturedAt = NOW - 120,
		attemptedAt = NOW - 120,
		error = null,
		groupWindows,
	}: {
		credentialId?: string;
		capturedAt?: number | null;
		attemptedAt?: number;
		error?: string | null;
		groupWindows?: ReturnType<typeof quota>[];
	} = {}) =>
		servedLogin(credentialId, {
			capturedAt,
			source: capturedAt === null ? null : "check",
			groupWindows:
				groupWindows ??
				(capturedAt === null
					? []
					: [
							quota("Gemini Models", "weekly", 72, NOW + 2 * 86_400),
							quota("Gemini Models", "5h", 20, NOW + 3_600),
							quota("Claude and GPT models", "5h", 0, null),
							quota("Claude and GPT models", "weekly", 100, NOW + 86_400),
						]),
			lastCheck: { checkedAt: attemptedAt, error },
		});
	const antigravity = (
		logins = [checked()],
		account: { id: string } | null = { id: "acc-g" },
	) =>
		usageSurface("antigravity").view({
			u5: report({ antigravityLogins: logins }),
			u24: null,
			working: 1,
			nowSec: NOW,
			account: account ?? undefined,
			collector: "not_installed",
			language: "en",
		});

	it("draws the group with the most room and lists each group's five hours and week", () => {
		const view = antigravity();
		// Gemini's week, although the other group is used up.
		expect(view.pct).toBe(72);
		expect(view.room).toBe("some");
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
		// agy reports no tokens, and nothing needs installing.
		expect(view.metrics).toEqual([
			{ label: t("usage.agents.working"), value: "1" },
		]);
		expect(view.offerCollectorInstall).toBe(false);
	});

	it("handles partial exhaustion below 60% and at 0%, all pools exhausted, single pool, and no pool exhausted", () => {
		const partialBelow60 = antigravity([
			checked({
				groupWindows: [
					quota("Gemini Models", "5h", 2, NOW + 3_600),
					quota("Gemini Models", "weekly", 52, NOW + 2 * 86_400),
					quota("Claude and GPT models", "5h", 100, NOW + 3_600),
					quota("Claude and GPT models", "weekly", 50, NOW + 86_400),
				],
			}),
		]);
		expect(partialBelow60.pct).toBe(52);
		expect(partialBelow60.room).toBe("some");
		expect(
			partialBelow60.limits.find((row) => row.id === "Claude and GPT models/5h")
				?.reached,
		).toBe(true);

		const partialAtZero = antigravity([
			checked({
				groupWindows: [
					quota("Gemini Models", "5h", 0, NOW + 3_600),
					quota("Gemini Models", "weekly", 0, NOW + 2 * 86_400),
					quota("Claude and GPT models", "5h", 100, NOW + 3_600),
					quota("Claude and GPT models", "weekly", 50, NOW + 86_400),
				],
			}),
		]);
		expect(partialAtZero.pct).toBe(0);
		expect(partialAtZero.room).toBe("some");

		const allExhausted = antigravity([
			checked({
				groupWindows: [
					quota("Gemini Models", "5h", 100, NOW + 3_600),
					quota("Gemini Models", "weekly", 52, NOW + 2 * 86_400),
					quota("Claude and GPT models", "5h", 100, NOW + 3_600),
					quota("Claude and GPT models", "weekly", 50, NOW + 86_400),
				],
			}),
		]);
		expect(allExhausted.pct).toBe(100);
		expect(allExhausted.room).toBe("none");

		const singlePoolExhausted = antigravity([
			checked({
				groupWindows: [
					quota("Gemini Models", "5h", 100, NOW + 3_600),
					quota("Gemini Models", "weekly", 40, NOW + 2 * 86_400),
				],
			}),
		]);
		expect(singlePoolExhausted.pct).toBe(100);
		expect(singlePoolExhausted.room).toBe("none");

		const noneExhausted = antigravity([
			checked({
				groupWindows: [
					quota("Gemini Models", "5h", 20, NOW + 3_600),
					quota("Gemini Models", "weekly", 52, NOW + 2 * 86_400),
					quota("Claude and GPT models", "5h", 35, NOW + 3_600),
					quota("Claude and GPT models", "weekly", 64, NOW + 86_400),
				],
			}),
		]);
		// The group with the most room, not the fuller one at 64%.
		expect(noneExhausted.pct).toBe(52);
		expect(noneExhausted.room).toBe("all");
	});

	it.each([
		["a reading", checked(), t("usage.source.checkedAgo", { ago: "2 min" })],
		[
			"a check that failed since",
			checked({ attemptedAt: NOW, error: "antigravity_usage_timeout" }),
			t("usage.source.accountCheckFailedKeepLast", { ago: "2 min" }),
		],
		[
			"a check that never succeeded",
			checked({ capturedAt: null, error: "antigravity_usage_timeout" }),
			t("usage.status.checkFailed"),
		],
		[
			"no check yet",
			checked({ credentialId: "acc-other" }),
			t("usage.status.noneObserved"),
		],
	])("says where the numbers came from after %s", (_, login, notice) => {
		expect(antigravity([login]).notices).toEqual([notice]);
	});

	it("says that the person's own login is not read instead of borrowing an account's quotas", () => {
		const view = antigravity([checked()], null);
		const notice = t("usage.source.defaultLoginNotRead", {
			provider: "Antigravity",
		});
		expect(view).toMatchObject({
			pct: null,
			limits: [],
			notices: [notice],
		});
	});
});

describe("the Grok Build usage view", () => {
	const grok = (login: Parameters<typeof servedLogin>[1]) =>
		usageSurface("grok").view({
			u5: report({ grokLogins: [servedLogin(null, login)] }),
			u24: null,
			working: 1,
			nowSec: NOW,
			account: undefined,
			collector: "not_installed",
			language: "en",
		});
	const read = { capturedAt: NOW - 120, source: "check" as const };

	it("draws the plan's week with its reset", () => {
		const view = grok({
			...read,
			weekly: { usedPercent: 27.5, resetsAt: NOW + 86_400 },
		});
		expect(view.pct).toBe(27.5);
		expect(view.room).toBeUndefined();
		expect(view.limits).toHaveLength(1);
		expect(view.limits[0]).toMatchObject({
			label: t("usage.window.weeklyAllModels"),
			value: "28%",
			reset: "Resets in 1 day",
		});
		expect(view.notices).toEqual([t("usage.source.checkedAgo", { ago: "2 min" })]);
		expect(view.metrics).toEqual([]);
	});

	it("names a monthly plan and shows a real zero", () => {
		const view = grok({
			...read,
			otherWindows: [{ name: "monthly", usedPercent: 0, resetsAt: null }],
		});
		expect(view.pct).toBe(0);
		expect(view.limits).toMatchObject([
			{ label: "Monthly", value: "0%", reset: null },
		]);
		const unnamed = grok({
			...read,
			otherWindows: [{ name: "plan", usedPercent: 5, resetsAt: null }],
		});
		expect(unnamed.limits[0].label).toBe(t("usage.limit.another"));
	});

	it("draws no share once the plan's window has reset or none was read", () => {
		for (const login of [
			{ ...read, weekly: { usedPercent: 90, resetsAt: NOW - 1 } },
			{ capturedAt: null, lastCheck: { checkedAt: NOW, error: "grok_usage_timeout" } },
		]) {
			expect(grok(login)).toMatchObject({ pct: null, limits: [] });
		}
	});
});
