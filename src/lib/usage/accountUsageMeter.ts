import { fullAccountWindow } from "../../../cli/lib/contracts/account-switch-limit.mjs";
import type { AccountLimit } from "../../../cli/lib/contracts/launch-account.mjs";
import { t } from "@/lib/i18n";
import type { UsageRecentReport } from "@/lib/ipc";
import { codexAccountUsage } from "@/lib/usage/usageAccounts";
import {
	accountLoginUsage,
	accountUsageCheck,
	type ResetWindow,
	shownResetWindows,
	type UncheckedUsage,
	uncheckedUsage,
} from "@/lib/usage/accountUsageSnapshots";
import type {
	LoginUsageWindow,
	RegisteredLoginUsage,
} from "@/lib/usage/registeredLoginUsage";
import {
	codexMeter,
	codexModelMeters,
	type CodexMeter,
	fmtReset,
	type GroupRoom,
	limitReached,
	type NamedLimitMeter,
	type ProviderUsage,
} from "@/lib/usage/usageMeter";
import type { Provider } from "@/types";

const EMPTY_USAGE: ProviderUsage = {
	input: 0,
	output: 0,
	cacheRead: 0,
	cacheWrite: 0,
	total: 0,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	rateLimits: [],
};

/** One account's limits for choosing between accounts: the general meter,
 * and the separate limits (a model's own budget) that are in use beside it.
 * A limit at 0% says nothing about which account to pick. `resetWindows`
 * are the last reading's windows that reset since, with no reading after
 * them; `unchecked` says the account's usage is not read until it is next
 * used. */
export interface AccountUsageMeter extends CodexMeter {
	full?: AccountLimit;
	separate: readonly NamedLimitMeter[];
	resetWindows: readonly ResetWindow[];
	unchecked: UncheckedUsage | null;
	/** A group of models has no current reading: its windows reset since the
	 * last one, so nothing says that it is used up. */
	unreadGroup?: boolean;
}

function accountMeter(
	general: CodexMeter,
	separate: readonly NamedLimitMeter[],
	resets: readonly ResetWindow[] = [],
	unchecked: UncheckedUsage | null = null,
): AccountUsageMeter {
	return {
		...general,
		separate: separate.filter((limit) => (limit.pct ?? 0) > 0),
		// The row's one general line shows the meter while it has a reading.
		resetWindows: shownResetWindows(resets, {
			fiveHour: general.pct != null,
			weekly: general.pct != null,
		}),
		unchecked,
	};
}

/** Provider-observed limits for one Claude account: its account usage
 * check, with its statusLine reading's 5-hour and weekly windows when that
 * one is newer, as the backend reads them, and each model's own weekly
 * window. Null when neither has observed the account — it never borrows the
 * active or aggregate account's limit. */
export function claudeAccountMeter(
	report: UsageRecentReport,
	credentialId: string | undefined | null,
	nowSec: number,
	model?: string | null,
): AccountUsageMeter | null {
	const usage = accountLoginUsage(report.claudeLogins, credentialId);
	const meter = registeredLoginMeter(usage, nowSec, model);
	if (!usage || !meter) return null;
	return {
		...meter,
		unchecked: uncheckedUsage(
			accountUsageCheck(usage),
			seconds(usage.capturedAtMs),
		),
	};
}

/** Provider-observed limit for one Codex credential: its account usage
 * check as the backend reads it, over its session logs' (`withCodexCheck`). */
export function codexAccountMeter(
	report: UsageRecentReport,
	credentialId: string | undefined | null,
	nowSec: number,
	model?: string | null,
): AccountUsageMeter | null {
	const logged = codexAccountUsage(report.codexAccounts, credentialId)?.usage;
	const login = accountLoginUsage(report.codexLogins, credentialId);
	if (!logged && !login) return null;
	const usage = withCodexCheck(logged ?? EMPTY_USAGE, login, nowSec);
	const meter = accountMeter(
		codexMeter(usage, nowSec),
		codexModelMeters(usage, nowSec),
	);
	return withSwitchLimit(meter, login, model, nowSec);
}

function withSwitchLimit(
	meter: AccountUsageMeter,
	usage: RegisteredLoginUsage | null,
	model: string | null | undefined,
	nowSec: number,
): AccountUsageMeter {
	const full = model === undefined ? null : fullAccountWindow(usage, model, nowSec * 1000);
	return full ? { ...meter, full } : meter;
}

const RESET_WINDOW: Record<
	RegisteredLoginUsage["resetWindows"][number]["kind"],
	"5h" | "weekly" | null
> = { fiveHour: "5h", weekly: "weekly", modelWeekly: "weekly", other: null };

const seconds = (ms: number | null) => (ms === null ? null : ms / 1000);

/** A window of a login's reading whose reset has not passed by `nowSec`:
 * the reading left out those that had reset when the host looked. */
function current<W extends LoginUsageWindow>(
	window: W | null,
	nowSec: number,
): W | null {
	return window &&
		(window.resetsAtMs === null || window.resetsAtMs / 1000 > nowSec)
		? window
		: null;
}

function limitMeter(
	window: LoginUsageWindow,
	limitId: string,
	limitName: string | null,
	kind: "5h" | "weekly" | null,
	nowSec: number,
): NamedLimitMeter {
	const resetLabel = fmtReset(seconds(window.resetsAtMs), nowSec);
	const weekly = kind === "weekly";
	return {
		limitId,
		limitName,
		pct: window.usedPercent,
		window: kind,
		resetLabel,
		weeklyPct: weekly ? window.usedPercent : null,
		weeklyResetLabel: weekly ? resetLabel : null,
	};
}

/** A login's 5-hour and weekly windows over every model that are current at
 * `nowSec`, as the limit fields of a provider's usage. */
export function loginGeneralLimits(
	usage: RegisteredLoginUsage,
	nowSec: number,
): Pick<
	ProviderUsage,
	| "usedPercent"
	| "usedPercentWeekly"
	| "resetsAt"
	| "weeklyResetsAt"
> {
	const fiveHour = current(usage.fiveHour, nowSec);
	const weekly = current(usage.weekly, nowSec);
	return {
		usedPercent: fiveHour?.usedPercent ?? null,
		usedPercentWeekly: weekly?.usedPercent ?? null,
		resetsAt: seconds(fiveHour?.resetsAtMs ?? null),
		weeklyResetsAt: seconds(weekly?.resetsAtMs ?? null),
	};
}

/** A Codex account's limits as its account usage check last read them, by
 * the backend's reader (`codexLogins`), over the usage its session logs
 * attribute to it: a check that read a limit that has not reset outranks
 * the logs, whose readings carry no time. The token ledger stays the logs'. */
export function withCodexCheck(
	usage: ProviderUsage,
	login: RegisteredLoginUsage | null,
	nowSec: number,
): ProviderUsage {
	const unreset = (limit: ReturnType<typeof loginGeneralLimits>) => ({
		...(limit.resetsAt != null && limit.resetsAt <= nowSec && { usedPercent: null, resetsAt: null }),
		...(limit.weeklyResetsAt != null && limit.weeklyResetsAt <= nowSec && {
			usedPercentWeekly: null,
			weeklyResetsAt: null,
		}),
	});
	const logged = () => ({
		...usage,
		...unreset(usage),
		rateLimits: (usage.rateLimits ?? []).map((limit) => ({ ...limit, ...unreset(limit) })),
	});
	if (!login) return logged();
	const general = loginGeneralLimits(login, nowSec);
	// A limit is known by its place: its identifier is not served.
	const rateLimits = login.separateLimits.flatMap((limit, index) => {
		const fiveHour = current(limit.fiveHour, nowSec);
		const weekly = current(limit.weekly, nowSec);
		if (!fiveHour && !weekly) return [];
		return [
			{
				limitId: `separate:${index}`,
				limitName: limit.name,
				usedPercent: fiveHour?.usedPercent ?? null,
				usedPercentWeekly: weekly?.usedPercent ?? null,
				resetsAt: seconds(fiveHour?.resetsAtMs ?? null),
				weeklyResetsAt: seconds(weekly?.resetsAtMs ?? null),
			},
		];
	});
	const read =
		general.usedPercent != null ||
		general.usedPercentWeekly != null ||
		rateLimits.length > 0;
	return read ? { ...usage, ...general, rateLimits } : logged();
}

/** A login's limits beside the two over every model that are current at
 * `nowSec`, 0% included: each model's own weekly window, then the others: a
 * monthly one by that name, and those Dure does not know with no name to show
 * (the provider's identifier is not one). */
export function loginSeparateMeters(
	usage: RegisteredLoginUsage,
	nowSec: number,
): NamedLimitMeter[] {
	return [
		...usage.modelWeekly
			.filter((window) => current(window, nowSec))
			.map((window) =>
				limitMeter(
					window,
					`model:${window.model}`,
					window.model,
					"weekly",
					nowSec,
				),
			),
		...usage.otherWindows
			.filter((window) => current(window, nowSec))
			.map((window, index) =>
				limitMeter(
					window,
					`other:${index}`,
					window.name === "monthly" ? t("usage.window.monthly") : null,
					null,
					nowSec,
				),
			),
	];
}

/** The windows of a login's reading that reset since it, with no reading
 * after them. */
export function loginResetWindows(usage: RegisteredLoginUsage): ResetWindow[] {
	return usage.resetWindows.map((reset, index) => ({
		id: `${reset.kind}:${reset.name ?? index}`,
		general: reset.kind === "fiveHour" || reset.kind === "weekly",
		name: reset.name,
		window: RESET_WINDOW[reset.kind],
		resetAt: reset.resetAtMs / 1000,
	}));
}

/** A login's reading, as a backend observed it on its own host
 * (`registeredLoginReadings`) or as this computer's usage report serves its
 * own accounts', as the meter an account row draws. A window whose reset
 * has passed since the host looked is left out. Quotas over a group of
 * models are the login's own limits, as Antigravity's are (#1925), so they
 * are kept at 0% too, each group in the order the reading names them and
 * its five hours before its week: a group's full five hours stops it
 * however much of its week is left. A window Dure does not know is left
 * out. */
export function registeredLoginMeter(
	usage: RegisteredLoginUsage | null,
	nowSec: number,
	model?: string | null,
): AccountUsageMeter | null {
	if (!usage) return null;
	const meter = accountMeter(
		codexMeter({ ...EMPTY_USAGE, ...loginGeneralLimits(usage, nowSec) }, nowSec),
		loginSeparateMeters(usage, nowSec),
		loginResetWindows(usage),
	);
	const groups = [...new Set(usage.groupWindows.map(({ group }) => group))];
	const quotas = usage.groupWindows
		.filter(
			(window) =>
				current(window, nowSec) &&
				(window.window === "5h" || window.window === "weekly"),
		)
		.sort(
			(a, b) =>
				groups.indexOf(a.group) - groups.indexOf(b.group) ||
				Number(a.window === "weekly") - Number(b.window === "weekly"),
		)
		.map((window) => ({
			...limitMeter(
				window,
				`${window.group}/${window.window}`,
				window.group,
				window.window as "5h" | "weekly",
				nowSec,
			),
			group: window.group,
			resetsAtMs: window.resetsAtMs,
		}));
	const unreadGroup = [...groups, ...usage.quotaGroups].some(
		(name) => !quotas.some(({ group }) => group === name),
	);
	return withSwitchLimit(
		{
			...meter,
			separate: [...meter.separate, ...quotas],
			...(unreadGroup ? { unreadGroup } : {}),
		},
		usage,
		model,
		nowSec,
	);
}

const fuller = (a: NamedLimitMeter, b: NamedLimitMeter) =>
	(b.pct ?? -1) > (a.pct ?? -1) ? b : a;

/** Which of a group's windows holds it: the fullest, or of two full ones the
 * one that resets last, as fullGroupWindow has it. */
const holding = (a: NamedLimitMeter, b: NamedLimitMeter) =>
	limitReached(a.pct) && limitReached(b.pct)
		? (b.resetsAtMs ?? 0) > (a.resetsAtMs ?? 0)
			? b
			: a
		: fuller(a, b);

/** An account's separate limits, each group of models by the one window that
 * decides whether the group runs. */
export function limitsByGroup(meter: AccountUsageMeter): NamedLimitMeter[] {
	const limits = new Map<string, NamedLimitMeter>();
	for (const limit of meter.separate) {
		const key = limit.group ?? limit.limitId;
		const fullest = limits.get(key);
		limits.set(key, fullest ? holding(fullest, limit) : limit);
	}
	return [...limits.values()];
}

/** Which groups of models have room; undefined for an account that has no
 * limits per group. */
export function groupRoom(meter: AccountUsageMeter): GroupRoom | undefined {
	const groups = limitsByGroup(meter).filter(({ group }) => group !== undefined);
	if (groups.length === 0) return undefined;
	const full = groups.filter(({ pct }) => limitReached(pct)).length;
	if (full === 0) return "all";
	return full < groups.length ? "some" : "none";
}

/** What sums up an account with no limit over every model: its fullest
 * limit. Quotas that each cover a group of models, such as Antigravity's,
 * count by the group with the most room: the account runs on while one group
 * has room. Null for an account with a general reading, with no limit read,
 * or whose groups that were read are full while another was not. */
export function separateLimitSummary(
	meter: AccountUsageMeter,
): NamedLimitMeter | null {
	const limits = limitsByGroup(meter);
	if (meter.pct != null || limits.length === 0) return null;
	const groups = limits.filter((limit) => limit.group !== undefined);
	if (groups.length === 0) return limits.reduce(fuller);
	const roomiest = groups.reduce((a, b) =>
		(b.pct ?? -1) < (a.pct ?? -1) ? b : a,
	);
	return meter.unreadGroup && limitReached(roomiest.pct) ? null : roomiest;
}

type ProviderAccountMeterResolver = (
	report: UsageRecentReport,
	credentialId: string | undefined,
	dir: string | undefined,
	nowSec: number,
	model?: string | null,
) => AccountUsageMeter | null;

const ACCOUNT_METER_RESOLVERS: Partial<
	Record<Provider, ProviderAccountMeterResolver>
> = {
	claude: (report, credentialId, _dir, nowSec, model) =>
		claudeAccountMeter(report, credentialId, nowSec, model),
	codex: (report, credentialId, _dir, nowSec, model) =>
		codexAccountMeter(report, credentialId, nowSec, model),
	antigravity: (report, credentialId, _dir, nowSec, model) =>
		registeredLoginMeter(
			accountLoginUsage(report.antigravityLogins, credentialId),
			nowSec,
			model,
		),
	grok: (report, credentialId, _dir, nowSec, model) => {
		const usage = accountLoginUsage(report.grokLogins, credentialId);
		const meter = registeredLoginMeter(usage, nowSec, model);
		// The plan is the login's one limit, so it is kept at 0% too.
		return usage && meter && { ...meter, separate: loginSeparateMeters(usage, nowSec) };
	},
};

export function supportsProviderAccountMeter(provider: Provider): boolean {
	return ACCOUNT_METER_RESOLVERS[provider] != null;
}

/** Resolves provider-observed account limits through one capability map so UI
 * surfaces do not duplicate concrete-provider branches. */
export function providerAccountMeter(
	provider: Provider,
	report: UsageRecentReport,
	credentialId: string | undefined,
	dir: string | undefined,
	nowSec: number,
	model?: string | null,
): AccountUsageMeter | null {
	return (
		ACCOUNT_METER_RESOLVERS[provider]?.(report, credentialId, dir, nowSec, model) ??
		null
	);
}

const WEEKLY_USAGE_READERS: Partial<Record<Provider, (
    report: UsageRecentReport, credentialId: string | undefined, nowSec: number,
) => number | null>> = {
    claude: (report, credentialId, nowSec) => current(accountLoginUsage(report.claudeLogins, credentialId)?.weekly ?? null, nowSec)?.usedPercent ?? null,
    codex: (report, credentialId, nowSec) => {
        const usage = withCodexCheck(codexAccountUsage(report.codexAccounts, credentialId)?.usage ?? EMPTY_USAGE, accountLoginUsage(report.codexLogins, credentialId), nowSec);
        return usage.weeklyResetsAt == null || usage.weeklyResetsAt > nowSec ? usage.usedPercentWeekly : null;
    },
};

/** The selected account's current week, using the existing profile readers. */
export function providerAccountWeeklyUse(
    provider: Provider,
    report: UsageRecentReport,
    credentialId: string | undefined,
    nowSec: number,
): number | null {
    return WEEKLY_USAGE_READERS[provider]?.(report, credentialId, nowSec) ?? null;
}
