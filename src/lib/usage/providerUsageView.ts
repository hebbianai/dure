// What a provider's usage surfaces say about the active account: the badge
// ring, limit rows (its hover shows them too: usageHover.ts), token rows,
// notices and whether to offer the Claude collector install. The badge popover and Settings → Stats & Usage
// both render this one view, so the two screens cannot drift apart again.
import { type Lang, t } from "@/lib/i18n";
import type { ClaudeCollectorState, UsageRecentReport } from "@/lib/ipc";
import {
	loginGeneralLimits,
	loginResetWindows,
	loginSeparateMeters,
	groupRoom,
	providerAccountMeter,
	separateLimitSummary,
	withCodexCheck,
} from "@/lib/usage/accountUsageMeter";
import { usageProviderName } from "@/lib/usage/accountUsageProfiles";
import {
	type AccountUsageCheck,
	accountLoginUsage,
	accountUsageCheck,
	type ResetWindow,
	shownResetWindows,
	type UncheckedUsage,
	uncheckedUsage,
} from "@/lib/usage/accountUsageSnapshots";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import {
	codexUnattributedUsage,
	codexUsageForAccount,
	NO_RATE_LIMIT,
} from "@/lib/usage/usageAccounts";
import {
	codexCreditsLabel,
	codexResetCreditsLabel,
	resetWindowView,
	separateLimitView,
	uncheckedUsageNote,
	usageDurationLabel,
	usageResetLabel,
	usageResetsInLabel,
	usageWindowLabel,
} from "@/lib/usage/usageLabels";
import {
	type CodexMeter,
	claudeMeter,
	claudeUsedTokens,
	codexMeter,
	codexModelMeters,
	fmtAgo,
	fmtReset,
	fmtTokens,
	type GroupRoom,
	highestPct,
	limitReached,
	type NamedLimitMeter,
	type ProviderUsage,
} from "@/lib/usage/usageMeter";

/** One limit with its use bar. `kind` says whether it is the provider's
 * general budget or a separate one, such as one model's own; `reached` says
 * it is used up, the one state its bar shows in the danger colour. A window
 * that reset with no reading since has no share (`pct` and `value` null),
 * only when it reset. */
export interface UsageLimitRow {
	id: string;
	kind: "general" | "model";
	label: string;
	value: string | null;
	pct: number | null;
	reached: boolean;
	reset: string | null;
	/** The same reset for a glance, in its largest unit (`in 23 hr`). */
	resetsIn: string | null;
	/** Whose limit it is, when the provider counts it apart (a model or a
	 * group of models), and the window it covers. `label` says both. */
	group: string | null;
	period: string | null;
}

export interface UsageMetricRow {
	label: string;
	value?: string | null;
}

export interface ProviderUsageView {
	/** The share the badge ring draws: the fullest limit, or for quotas per
	 * group of models the group with the most room (separateLimitSummary);
	 * null without a reading. */
	pct: number | null;
	/** Which groups of models have room, where the limits are per group. */
	room?: GroupRoom;
	limits: UsageLimitRow[];
	metrics: UsageMetricRow[];
	notices: string[];
	/** Offer to install the statusLine collector that measures Claude's %. */
	offerCollectorInstall: boolean;
}

export interface UsageViewInput {
	u5: UsageRecentReport;
	u24: UsageRecentReport | null;
	/** Agents of this provider working now. */
	working: number;
	nowSec: number;
	/** The active credential; undefined is the default login. */
	account: { id?: string; dir?: string } | undefined;
	collector: ClaudeCollectorState | null;
	/** The language `t()` renders in, for the weekday and time of a reset. */
	language: Lang;
}

const resetIn = (duration: string | null) =>
	usageResetLabel(usageDurationLabel(duration));

const presentNotices = (notices: readonly (string | null)[]) =>
	notices.filter((notice): notice is string => notice != null);

function limitRow(
	row: Pick<UsageLimitRow, "id" | "kind" | "label" | "pct" | "reset"> &
		Partial<UsageLimitRow>,
): UsageLimitRow {
	return {
		resetsIn: null,
		group: null,
		period: null,
		...row,
		value: row.pct == null ? null : `${Math.round(row.pct)}%`,
		reached: limitReached(row.pct),
	};
}

/** A provider's general budget: its 5-hour and weekly windows, each with
 * its own reset. `weeklyReset` is the provider's wording of the weekly one. */
function generalLimitRows(
	idPrefix: string,
	usage: ReturnType<typeof loginGeneralLimits>,
	nowSec: number,
	weeklyReset: string | null,
): UsageLimitRow[] {
	const rows: UsageLimitRow[] = [];
	if (usage.usedPercent != null) {
		const remaining = fmtReset(usage.resetsAt, nowSec);
		rows.push(
			limitRow({
				id: `${idPrefix}-5h`,
				kind: "general",
				label: t("usage.limit.fiveHour"),
				pct: usage.usedPercent,
				reset: resetIn(remaining),
				resetsIn: usageResetsInLabel(remaining),
			}),
		);
	}
	if (usage.usedPercentWeekly != null) {
		rows.push(
			limitRow({
				id: `${idPrefix}-weekly`,
				kind: "general",
				label: t("usage.window.weeklyAllModels"),
				pct: usage.usedPercentWeekly,
				reset: weeklyReset,
				resetsIn: usageResetsInLabel(fmtReset(usage.weeklyResetsAt, nowSec)),
			}),
		);
	}
	return rows;
}

/** Separate budgets, such as each model's own: a row for each window. Only a
 * name the provider gave makes a group, so limits without one stay apart. */
function separateLimitRows(
	meters: readonly NamedLimitMeter[],
	fallbackName: string,
): UsageLimitRow[] {
	return meters.flatMap((meter) => {
		// The ring counts a model's five hours too, so they get their own row.
		const windows: NamedLimitMeter[] =
			meter.window === "5h" && meter.weeklyPct != null
				? [
						{
							...meter,
							limitId: `${meter.limitId}/5h`,
							weeklyPct: null,
							weeklyResetLabel: null,
						},
						meter,
					]
				: [meter];
		return windows.map((window) => {
			const view = separateLimitView(window, fallbackName);
			return limitRow({
				id: view.id,
				kind: "model",
				label: view.label,
				pct: view.pct,
				reset: resetIn(view.resetLabel),
				resetsIn: usageResetsInLabel(view.resetLabel),
				group: meter.limitName ? view.name : null,
				period: usageWindowLabel(view.window),
			});
		});
	});
}

/** How the account usage check's last success came about; null without one. */
function accountCheckSource(
	check: AccountUsageCheck | undefined,
	nowSec: number,
): string | null {
	if (!check?.capturedAt) return null;
	const ago = usageDurationLabel(fmtAgo(check.capturedAt, nowSec)) ?? "—";
	return check.error
		? t("usage.source.accountCheckFailedKeepLast", { ago })
		: t("usage.source.checkedAgo", { ago });
}

// ── Claude ────────────────────────────────────────────────────────────────

interface ClaudeFacts {
	/** Some account's limits were read, so a missing reading is this
	 * account's own. A check's attempt alone reads none. */
	scoped: boolean;
	check: AccountUsageCheck | undefined;
	/** When the account's limits were read, in epoch seconds. */
	capturedAt: number | null;
	/** The limits came from the account usage check, not the statusLine. */
	fromCheck: boolean;
	/** The check reads the account again only once its login is renewed. */
	unchecked: UncheckedUsage | null;
	usage: ProviderUsage;
	usedTokens: number;
	meter: CodexMeter;
	separateMeters: NamedLimitMeter[];
	/** The last reading's windows that reset since. */
	resetWindows: ResetWindow[];
}

function claudeFacts(
	u5: UsageRecentReport,
	account: { id?: string; dir?: string } | undefined,
	nowSec: number,
): ClaudeFacts {
	// Limits are the active account's, as the backend reads them; tokens are
	// the shared store's total.
	const login = accountLoginUsage(u5.claudeLogins, account?.id);
	const scoped =
		u5.claudeLogins?.some(
			(entry) => parseLoginUsage(entry.usage)?.capturedAtMs != null,
		) ?? false;
	const check = accountUsageCheck(login);
	const usage: ProviderUsage = {
		...u5.claude,
		...NO_RATE_LIMIT,
		...(login && loginGeneralLimits(login, nowSec)),
	};
	const capturedAt =
		login?.capturedAtMs == null ? null : login.capturedAtMs / 1000;
	const meter = claudeMeter(usage, nowSec);
	return {
		scoped,
		check,
		capturedAt,
		fromCheck: login?.source === "check",
		unchecked: uncheckedUsage(check, capturedAt),
		usage,
		usedTokens: claudeUsedTokens(usage),
		meter,
		separateMeters: login ? loginSeparateMeters(login, nowSec) : [],
		resetWindows: login ? loginResetWindows(login) : [],
	};
}

/** `inline` is the form that stands after another text on the same line. */
export function weekdayResetLabel(
	resetAt: number | null,
	nowSec: number,
	language: Lang,
	inline = false,
): string | null {
	if (!resetAt || resetAt <= nowSec) return null;
	const date = new Date(resetAt * 1000);
	const weekday = new Intl.DateTimeFormat(language, {
		weekday: "short",
	}).format(date);
	const time = new Intl.DateTimeFormat(language, {
		hour: "numeric",
		minute: "2-digit",
	}).format(date);
	return t(inline ? "usage.reset.inlineWeekdayTime" : "usage.reset.atWeekdayTime", { weekday, time });
}

/** The check's windows that reset since its last reading, beside the
 * general rows still read currently, that `shown` keeps: what each is and
 * when it reset. */
function claudeResetRows(
	facts: ClaudeFacts,
	nowSec: number,
	language: Lang,
	shown: (reset: ResetWindow) => boolean,
): UsageLimitRow[] {
	const { usage } = facts;
	return shownResetWindows(facts.resetWindows, {
		fiveHour: usage.usedPercent != null,
		weekly: usage.usedPercentWeekly != null,
	}).filter(shown).map((reset) => {
		const view = resetWindowView(reset, nowSec, language);
		return limitRow({
			id: `claude-reset-${reset.id}`,
			kind: reset.general ? "general" : "model",
			label: view.label,
			pct: null,
			reset: t("usage.reset.passedStandalone", { time: view.time }),
		});
	});
}

function claudeLimits(
	facts: ClaudeFacts,
	nowSec: number,
	language: Lang,
): UsageLimitRow[] {
	const { usage } = facts;
	const resets = (shown: (reset: ResetWindow) => boolean) =>
		claudeResetRows(facts, nowSec, language, shown);
	// A window keeps its place once it reset: five hours, the week, the models.
	return [
		...resets(({ general, window }) => general && window === "5h"),
		...generalLimitRows(
			"claude",
			usage,
			nowSec,
			weekdayResetLabel(usage.weeklyResetsAt, nowSec, language),
		),
		...resets(({ general, window }) => general && window !== "5h"),
		...separateLimitRows(facts.separateMeters, t("usage.limit.another")),
		...resets(({ general }) => !general),
	];
}

/** Before any limit is measured, tokens are all there is, so the rows stay
 * short; beside limits, they break the tokens down. */
function claudeMetrics(
	facts: ClaudeFacts,
	limitsShown: boolean,
	u24: UsageRecentReport | null,
	working: number,
): UsageMetricRow[] {
	const { usage } = facts;
	const fiveHour = {
		label: t("usage.tokens.fiveHour"),
		value: fmtTokens(facts.usedTokens),
	};
	const dailyTotal = fmtTokens(u24?.claude.total ?? 0);
	if (!limitsShown) {
		return [
			fiveHour,
			{
				label: t("usage.tokens.last24hWithWorking", {
					total: dailyTotal,
					n: working,
				}),
			},
		];
	}
	return [
		fiveHour,
		{
			label: t("usage.tokens.breakdownLabel"),
			value: `${fmtTokens(usage.input)} · ${fmtTokens(usage.output)} · ${fmtTokens(usage.cacheWrite)}`,
		},
		{ label: t("usage.tokens.last24hTotal"), value: dailyTotal },
		{ label: t("usage.agents.working"), value: String(working) },
	];
}

/** Where the numbers came from, or why there are none, in exactly one
 * sentence; a check that waits for the account's next use says since when
 * the numbers stand, then what renews them. */
function claudeSource(
	facts: ClaudeFacts,
	collector: ClaudeCollectorState | null,
	nowSec: number,
	language: Lang,
): string[] {
	if (facts.unchecked) {
		const note = uncheckedUsageNote(facts.unchecked, nowSec, language);
		return [note.label, note.hint];
	}
	return [claudeSourceSentence(facts, collector, nowSec)];
}

/** With the collector installed, advice to install it would be wrong, so
 * that state has its own sentence. */
function claudeSourceSentence(
	facts: ClaudeFacts,
	collector: ClaudeCollectorState | null,
	nowSec: number,
): string {
	const { meter } = facts;
	const checked = facts.fromCheck
		? accountCheckSource(facts.check, nowSec)
		: null;
	if (checked) return checked;
	if (meter.pct != null) {
		const ago = usageDurationLabel(
			fmtAgo(facts.capturedAt, nowSec),
		);
		return ago
			? t("usage.source.statusLineCapturedDetail", { ago })
			: t("usage.source.statusLine");
	}
	if (collector === "foreign") return t("usage.collector.foreignStatusLine");
	if (facts.scoped) return t("usage.account.noHistoryYet");
	return collector === "installed"
		? t("usage.collector.installedNotice")
		: t("usage.collector.missingPct");
}

function claudeUsageView({
	u5,
	u24,
	working,
	nowSec,
	account,
	collector,
	language,
}: UsageViewInput): ProviderUsageView {
	const facts = claudeFacts(u5, account, nowSec);
	const limits = claudeLimits(facts, nowSec, language);
	const limitsShown = limits.length > 0;
	return {
		pct: highestPct([facts.meter, ...facts.separateMeters]),
		limits,
		metrics: claudeMetrics(facts, limitsShown, u24, working),
		notices: presentNotices([
			...claudeSource(facts, collector, nowSec, language),
			// The check failed and the limits shown are not its own.
			facts.check?.error && !facts.fromCheck && !facts.unchecked
				? t("usage.status.checkFailed")
				: null,
			limitsShown
				? t("usage.attribution.sharedTokens").replace(" %", " %")
				: null,
		]),
		offerCollectorInstall:
			facts.meter.pct == null && collector === "not_installed",
	};
}

// ── Codex ─────────────────────────────────────────────────────────────────

interface CodexFacts {
	/** Some sessions are attributed to accounts, so the numbers are this
	 * account's alone. */
	scoped: boolean;
	/** This account is known only from reattach observations. */
	observedOnly: boolean;
	check: AccountUsageCheck | undefined;
	usage: ProviderUsage;
	dailyTotal: number;
	unattributedTotal: number;
	meter: CodexMeter;
	modelMeters: NamedLimitMeter[];
	weeklyReset: string | null;
}

function codexFacts(
	u5: UsageRecentReport,
	u24: UsageRecentReport | null,
	credentialId: string | undefined,
	nowSec: number,
): CodexFacts {
	const resolved = codexUsageForAccount(
		u5.codex,
		u5.codexAccounts,
		credentialId,
	);
	const login = accountLoginUsage(u5.codexLogins, credentialId);
	const usage = withCodexCheck(resolved.usage, login, nowSec);
	return {
		scoped: resolved.scoped,
		observedOnly: Boolean(resolved.observedOnly),
		check: accountUsageCheck(login),
		usage,
		dailyTotal: u24
			? codexUsageForAccount(u24.codex, u24.codexAccounts, credentialId).usage
					.total
			: 0,
		unattributedTotal:
			codexUnattributedUsage(u5.codexAccounts)?.usage.total ?? 0,
		meter: codexMeter(usage, nowSec),
		modelMeters: codexModelMeters(usage, nowSec),
		weeklyReset: fmtReset(usage.weeklyResetsAt, nowSec),
	};
}

function codexNotices(facts: CodexFacts, nowSec: number): string[] {
	const { check } = facts;
	const ago = usageDurationLabel(fmtAgo(check?.capturedAt, nowSec)) ?? "—";
	const source = check?.capturedAt
		? check.error
			? t("usage.source.appServerFailedKeepLast", { ago })
			: t("usage.source.appServerCaptured", { ago })
		: check?.error
			? t("usage.status.checkFailed")
			: facts.meter.pct == null && facts.modelMeters.length === 0
				? t("usage.status.noneObserved")
				: t("usage.source.sessionRecord");
	// Sessions from before the attribution journal, or started outside the
	// app, belong to no known account: say so rather than count them as the
	// active account's.
	if (!facts.scoped) {
		return [source, t("usage.attribution.noneTotal")];
	}
	return presentNotices([
		source,
		facts.observedOnly ? t("usage.attribution.observedOnly") : null,
		facts.unattributedTotal > 0
			? t("usage.attribution.unattributedExcluded", {
					total: fmtTokens(facts.unattributedTotal),
				})
			: null,
	]);
}

function codexUsageView({
	u5,
	u24,
	working,
	nowSec,
	account,
}: UsageViewInput): ProviderUsageView {
	const facts = codexFacts(u5, u24, account?.id, nowSec);
	return {
		pct: highestPct([facts.meter, ...facts.modelMeters]),
		limits: [
			...generalLimitRows(
				"codex",
				facts.usage,
				nowSec,
				resetIn(facts.weeklyReset),
			),
			...separateLimitRows(facts.modelMeters, t("usage.codex.separateModel")),
		],
		metrics: [
			{
				label: t("usage.tokens.last24hTotal"),
				value: fmtTokens(facts.dailyTotal),
			},
			{ label: t("usage.agents.working"), value: String(working) },
		],
		notices: codexNotices(facts, nowSec),
		offerCollectorInstall: false,
	};
}

// ── Antigravity ───────────────────────────────────────────────────────────

/** Antigravity limits each group of its models and nothing over all of them,
 * and reports no tokens: its quotas are all there is to show. */
function antigravityUsageView({
	u5,
	working,
	nowSec,
	account,
}: UsageViewInput): ProviderUsageView {
	const meter = providerAccountMeter(
		"antigravity",
		u5,
		account?.id,
		account?.dir,
		nowSec,
	);
	const check = accountUsageCheck(
		accountLoginUsage(u5.antigravityLogins, account?.id),
	);
	const source = account
		? (accountCheckSource(check, nowSec) ??
			t(check?.error ? "usage.status.checkFailed" : "usage.status.noneObserved"))
		: t("usage.source.defaultLoginNotRead", {
				provider: usageProviderName("antigravity"),
			});
	return {
		pct: (meter && separateLimitSummary(meter)?.pct) ?? null,
		room: meter ? groupRoom(meter) : undefined,
		limits: separateLimitRows(meter?.separate ?? [], t("usage.limit.another")),
		metrics: [{ label: t("usage.agents.working"), value: String(working) }],
		notices: [source],
		offerCollectorInstall: false,
	};
}

// ── Grok Build ────────────────────────────────────────────────────────────

/** Grok Build reports one limit, its plan's, and no tokens. */
function grokUsageView({
	u5,
	nowSec,
	account,
}: UsageViewInput): ProviderUsageView {
	const login = accountLoginUsage(u5.grokLogins, account?.id);
	const general = login && loginGeneralLimits(login, nowSec);
	const weekly = general?.usedPercentWeekly ?? null;
	const weeklyReset = fmtReset(general?.weeklyResetsAt, nowSec);
	const other = login ? loginSeparateMeters(login, nowSec) : [];
	const check = accountUsageCheck(login);
	const source =
		accountCheckSource(check, nowSec) ??
		t(check?.error ? "usage.status.checkFailed" : "usage.status.noneObserved");
	return {
		pct: weekly ?? highestPct(other),
		limits: [
			...(general
				? generalLimitRows("grok", general, nowSec, resetIn(weeklyReset))
				: []),
			...separateLimitRows(other, t("usage.limit.another")),
		],
		// An agent started by one of its names can run an older program on
		// another login, so no count of agents is this plan's.
		metrics: [],
		notices: [source],
		offerCollectorInstall: false,
	};
}

// ── Every provider ────────────────────────────────────────────────────────

/** What differs between the providers' usage surfaces. */
interface UsageSurface {
	view: (input: UsageViewInput) => ProviderUsageView;
	/** Names a separate limit the provider gave no name. */
	separateLimitName: () => string;
	/** What an account has left to run on beside its limits, where the
	 * provider reports it. */
	credits?: (
		u5: UsageRecentReport,
		id: string | undefined,
		nowSec: number,
		limitReached: boolean,
	) => string[];
}

const USAGE_SURFACES: Record<UsageRefreshProvider, UsageSurface> = {
	claude: {
		view: claudeUsageView,
		separateLimitName: () => t("usage.limit.another"),
	},
	codex: {
		view: codexUsageView,
		separateLimitName: () => t("usage.codex.separateModel"),
		credits: (u5, id, nowSec, reached) => {
			const login = accountLoginUsage(u5.codexLogins, id);
			const check = accountUsageCheck(login);
			return [
				codexResetCreditsLabel(
					check,
					login?.usageResetsAvailable ?? null,
					nowSec,
				),
				codexCreditsLabel(check, login?.credits ?? null, nowSec, reached),
			];
		},
	},
	antigravity: {
		view: antigravityUsageView,
		separateLimitName: () => t("usage.limit.another"),
	},
	grok: {
		view: grokUsageView,
		separateLimitName: () => t("usage.limit.another"),
	},
};

export function usageSurface(provider: UsageRefreshProvider): UsageSurface {
	return USAGE_SURFACES[provider];
}
