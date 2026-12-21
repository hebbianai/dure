import type {
	AntigravityUsageSnapshot,
	ClaudeUsageSnapshot,
	CodexUsageSnapshot,
	UsageRecentReport,
} from "@/lib/ipc";
import {
	claudeAccountRateLimit,
	codexAccountUsage,
	type ClaudeAccountRateLimit,
	type CodexAccountUsage,
} from "@/lib/usage/usageAccounts";
import {
	accountSnapshotForCredential,
	applyClaudeSnapshot,
	applyCodexSnapshot,
	claudeResetWindows,
	claudeSeparateMeters,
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
	claudeMeter,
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

/** One Claude account's 5-hour and weekly limits: the statusLine reading of
 * its profile directory, with its account usage check laid over it when the
 * check is newer. Undefined when neither has observed the account — it
 * never borrows the active or aggregate account's limit. */
export function claudeAccountUsage(
	accounts: ClaudeAccountRateLimit[] | undefined,
	snapshots: readonly ClaudeUsageSnapshot[] | undefined,
	credentialId: string | undefined | null,
	dir: string | undefined | null,
	nowSec: number,
):
	| { usage: ProviderUsage; snapshot: ClaudeUsageSnapshot | undefined }
	| undefined {
	const entry = claudeAccountRateLimit(accounts, dir);
	const snapshot = accountSnapshotForCredential(snapshots, credentialId);
	if (!entry && !snapshot) return undefined;
	const statusLine: ProviderUsage = entry
		? {
				...EMPTY_USAGE,
				usedPercent: entry.usedPercent,
				usedPercentWeekly: entry.usedPercentWeekly,
				resetsAt: entry.resetsAt,
				weeklyResetsAt: entry.weeklyResetsAt,
				usedPercentCapturedAt: entry.usedPercentCapturedAt,
			}
		: EMPTY_USAGE;
	return { usage: applyClaudeSnapshot(statusLine, snapshot, nowSec), snapshot };
}

/** Provider-observed limits for one Claude account, with each model's own
 * weekly window from its account usage check. */
export function claudeAccountMeter(
	accounts: ClaudeAccountRateLimit[] | undefined,
	snapshots: readonly ClaudeUsageSnapshot[] | undefined,
	credentialId: string | undefined | null,
	dir: string | undefined | null,
	nowSec: number,
): AccountUsageMeter | null {
	const observed = claudeAccountUsage(
		accounts,
		snapshots,
		credentialId,
		dir,
		nowSec,
	);
	if (!observed) return null;
	return accountMeter(
		claudeMeter(observed.usage, nowSec),
		claudeSeparateMeters(observed.snapshot, nowSec),
		claudeResetWindows(
			observed.snapshot,
			nowSec,
			observed.usage.usedPercentCapturedAt,
		),
		uncheckedUsage(observed.snapshot, observed.usage.usedPercentCapturedAt),
	);
}

/** Provider-observed limit for one Codex credential. App Server snapshots
 * override session-log limits without changing the account's token ledger. */
export function codexAccountMeter(
	accounts: CodexAccountUsage[] | undefined,
	snapshots: readonly CodexUsageSnapshot[] | undefined,
	credentialId: string | undefined | null,
	nowSec: number,
): AccountUsageMeter | null {
	const logged = codexAccountUsage(accounts, credentialId)?.usage;
	const snapshot = accountSnapshotForCredential(snapshots, credentialId);
	if (!logged && !snapshot) return null;
	const usage = applyCodexSnapshot(logged ?? EMPTY_USAGE, snapshot);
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

/** A login a backend observed on its own host (`registeredLoginReadings`),
 * as the same meter a row of this computer's accounts draws. A window whose
 * reset has passed since the host looked is left out, as the local readers
 * leave it. Quotas over a group of models are the login's own limits, as
 * Antigravity's are, so they are kept at 0% too. */
export function registeredLoginMeter(
	usage: RegisteredLoginUsage | null,
	nowSec: number,
): AccountUsageMeter | null {
	if (!usage) return null;
	const seconds = (ms: number | null) => (ms === null ? null : ms / 1000);
	const current = <W extends LoginUsageWindow>(window: W | null) =>
		window && (window.resetsAtMs === null || window.resetsAtMs / 1000 > nowSec)
			? window
			: null;
	const limit = (
		window: LoginUsageWindow,
		limitId: string,
		limitName: string | null,
		kind: "5h" | "weekly" | null,
	): NamedLimitMeter => {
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
	};
	const fiveHour = current(usage.fiveHour);
	const weekly = current(usage.weekly);
	const general = codexMeter(
		{
			...EMPTY_USAGE,
			usedPercent: fiveHour?.usedPercent ?? null,
			usedPercentWeekly: weekly?.usedPercent ?? null,
			resetsAt: seconds(fiveHour?.resetsAtMs ?? null),
			weeklyResetsAt: seconds(weekly?.resetsAtMs ?? null),
			usedPercentCapturedAt: seconds(usage.capturedAtMs),
		},
		nowSec,
	);
	const meter = accountMeter(
		general,
		[
			...usage.modelWeekly
				.filter((window) => current(window))
				.map((window) =>
					limit(window, `model:${window.model}`, window.model, "weekly"),
				),
			...usage.otherWindows
				.filter((window) => current(window))
				.map((window, index) => limit(window, `other:${index}`, null, null)),
		],
		usage.resetWindows.map((reset) => ({
			id: `${reset.kind}:${reset.name ?? ""}`,
			general: reset.kind === "fiveHour" || reset.kind === "weekly",
			name: reset.name,
			window: RESET_WINDOW[reset.kind],
			resetAt: reset.resetAtMs / 1000,
		})),
	);
	const quotas = usage.groupWindows
		.filter(
			(window) =>
				current(window) &&
				(window.window === "5h" || window.window === "weekly"),
		)
		.map((window) =>
			limit(
				window,
				`${window.group}/${window.window}`,
				window.group,
				window.window as "5h" | "weekly",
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
	claude: (report, credentialId, dir, nowSec) =>
		claudeAccountMeter(
			report.claudeAccounts,
			report.claudeAccountSnapshots,
			credentialId,
			dir,
			nowSec,
		),
	codex: (report, credentialId, _dir, nowSec) =>
		codexAccountMeter(
			report.codexAccounts,
			report.codexAccountSnapshots,
			credentialId,
			nowSec,
		),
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
  report: UsageRecentReport, credentialId: string | undefined, dir: string | undefined, nowSec: number,
) => ProviderUsage | undefined>> = {
  claude: (report, credentialId, dir, nowSec) => claudeAccountUsage(report.claudeAccounts, report.claudeAccountSnapshots, credentialId, dir, nowSec)?.usage,
  codex: (report, credentialId) => applyCodexSnapshot(codexAccountUsage(report.codexAccounts, credentialId)?.usage ?? EMPTY_USAGE, accountSnapshotForCredential(report.codexAccountSnapshots, credentialId)),
};

/** The selected account's current week, using the existing profile readers. */
export function providerAccountWeeklyUse(
  provider: Provider,
  report: UsageRecentReport,
  credentialId: string | undefined,
  dir: string | undefined,
  nowSec: number,
): number | null {
  const usage = WEEKLY_USAGE_READERS[provider]?.(report, credentialId, dir, nowSec);
  return usage && (usage.weeklyResetsAt == null || usage.weeklyResetsAt > nowSec)
    ? usage.usedPercentWeekly : null;
}
