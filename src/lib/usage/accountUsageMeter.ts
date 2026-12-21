import type { AntigravityUsageSnapshot, UsageRecentReport } from "@/lib/ipc";
import { codexAccountUsage } from "@/lib/usage/usageAccounts";
import {
	accountLoginUsage,
	accountSnapshotForCredential,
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
	usedPercentCapturedAt: null,
	rateLimits: [],
};

/** One account's limits for choosing between accounts: the general meter,
 * and the separate limits (a model's own budget) that are in use beside it.
 * A limit at 0% says nothing about which account to pick. `resetWindows`
 * are the last reading's windows that reset since, with no reading after
 * them; `unchecked` says the account's usage is not read until it is next
 * used. */
export interface AccountUsageMeter extends CodexMeter {
	separate: readonly NamedLimitMeter[];
	resetWindows: readonly ResetWindow[];
	unchecked: UncheckedUsage | null;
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
): AccountUsageMeter | null {
	const usage = accountLoginUsage(report.claudeLogins, credentialId);
	const meter = registeredLoginMeter(usage, nowSec);
	if (!usage || !meter) return null;
	return {
		...meter,
		unchecked: uncheckedUsage(
			accountSnapshotForCredential(report.claudeAccountSnapshots, credentialId),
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
): AccountUsageMeter | null {
	const logged = codexAccountUsage(report.codexAccounts, credentialId)?.usage;
	const login = accountLoginUsage(report.codexLogins, credentialId);
	if (!logged && !login) return null;
	const usage = withCodexCheck(logged ?? EMPTY_USAGE, login, nowSec);
	return accountMeter(
		codexMeter(usage, nowSec),
		codexModelMeters(usage, nowSec),
	);
}

/** One Dure Antigravity account's quotas (#1925). agy limits each group of
 * its models over five hours and over a week, and nothing over every model,
 * so the general meter stays empty and each quota is a separate limit of its
 * own, the group's five hours before its week: a group's full five hours
 * stops it however much of its week is left. A quota at 0% is kept, since it
 * is one of the account's own limits. One whose reset has passed, or a window
 * Dure does not know, is left out until the next check reads it. */
function antigravityAccountMeter(
	snapshots: readonly AntigravityUsageSnapshot[] | undefined,
	credentialId: string | undefined | null,
	nowSec: number,
): AccountUsageMeter | null {
	const snapshot = accountSnapshotForCredential(snapshots, credentialId);
	if (!snapshot) return null;
	const groups = [
		...new Set((snapshot.buckets ?? []).map(({ group }) => group)),
	];
	const separate = (snapshot.buckets ?? [])
		.filter(
			(bucket) =>
				(bucket.window === "5h" || bucket.window === "weekly") &&
				(bucket.resetsAt == null || bucket.resetsAt > nowSec),
		)
		.sort(
			(a, b) =>
				groups.indexOf(a.group) - groups.indexOf(b.group) ||
				Number(a.window === "weekly") - Number(b.window === "weekly"),
		)
		.map((bucket): NamedLimitMeter => {
			const weekly = bucket.window === "weekly";
			const resetLabel = fmtReset(bucket.resetsAt, nowSec);
			return {
				// agy's IDs need not be unique across groups.
				limitId: `${bucket.group}/${bucket.id}`,
				limitName: bucket.group,
				pct: bucket.usedPercent,
				window: weekly ? "weekly" : "5h",
				resetLabel,
				weeklyPct: weekly ? bucket.usedPercent : null,
				weeklyResetLabel: weekly ? resetLabel : null,
			};
		});
	return {
		pct: null,
		window: null,
		resetLabel: null,
		separate,
		resetWindows: [],
		unchecked: null,
	};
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
	| "usedPercentCapturedAt"
> {
	const fiveHour = current(usage.fiveHour, nowSec);
	const weekly = current(usage.weekly, nowSec);
	return {
		usedPercent: fiveHour?.usedPercent ?? null,
		usedPercentWeekly: weekly?.usedPercent ?? null,
		resetsAt: seconds(fiveHour?.resetsAtMs ?? null),
		weeklyResetsAt: seconds(weekly?.resetsAtMs ?? null),
		usedPercentCapturedAt: seconds(usage.capturedAtMs),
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
	if (!login) return usage;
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
	return read ? { ...usage, ...general, rateLimits } : usage;
}

/** A login's limits beside the two over every model that are current at
 * `nowSec`, 0% included: each model's own weekly window, then windows Dure
 * does not know, with no name to show (the provider's identifier is not
 * one). */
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
				limitMeter(window, `other:${index}`, null, null, nowSec),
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
 * models are the login's own limits, as Antigravity's are, so they are kept
 * at 0% too. */
export function registeredLoginMeter(
	usage: RegisteredLoginUsage | null,
	nowSec: number,
): AccountUsageMeter | null {
	if (!usage) return null;
	const meter = accountMeter(
		codexMeter({ ...EMPTY_USAGE, ...loginGeneralLimits(usage, nowSec) }, nowSec),
		loginSeparateMeters(usage, nowSec),
		loginResetWindows(usage),
	);
	const quotas = usage.groupWindows
		.filter(
			(window) =>
				current(window, nowSec) &&
				(window.window === "5h" || window.window === "weekly"),
		)
		.map((window) =>
			limitMeter(
				window,
				`${window.group}/${window.window}`,
				window.group,
				window.window as "5h" | "weekly",
				nowSec,
			),
		);
	return { ...meter, separate: [...meter.separate, ...quotas] };
}

/** What sums up an account with no limit over every model, such as
 * Antigravity's, whose quotas each cover a group of models: its fullest
 * quota. Null for an account with such a limit, or with no quota read. */
export function tightestSeparateLimit(
	meter: AccountUsageMeter,
): NamedLimitMeter | null {
	if (meter.pct != null || meter.separate.length === 0) return null;
	return meter.separate.reduce((tightest, limit) =>
		(limit.pct ?? -1) > (tightest.pct ?? -1) ? limit : tightest,
	);
}

type ProviderAccountMeterResolver = (
	report: UsageRecentReport,
	credentialId: string | undefined,
	dir: string | undefined,
	nowSec: number,
) => AccountUsageMeter | null;

const ACCOUNT_METER_RESOLVERS: Partial<
	Record<Provider, ProviderAccountMeterResolver>
> = {
	claude: (report, credentialId, _dir, nowSec) =>
		claudeAccountMeter(report, credentialId, nowSec),
	codex: (report, credentialId, _dir, nowSec) =>
		codexAccountMeter(report, credentialId, nowSec),
	antigravity: (report, credentialId, _dir, nowSec) =>
		antigravityAccountMeter(
			report.antigravityAccountSnapshots,
			credentialId,
			nowSec,
		),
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
): AccountUsageMeter | null {
	return (
		ACCOUNT_METER_RESOLVERS[provider]?.(report, credentialId, dir, nowSec) ??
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
