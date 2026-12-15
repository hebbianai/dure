import type {
	AntigravityUsageBucket,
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
import {
	claudeMeter,
	codexMeter,
	codexModelMeters,
	type CodexMeter,
	fmtReset,
	type NamedLimitMeter,
	type ProviderUsage,
	rateLimitMeter,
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
): { usage: ProviderUsage; snapshot: ClaudeUsageSnapshot | undefined } | undefined {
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
	return accountMeter(codexMeter(usage, nowSec), codexModelMeters(usage, nowSec));
}

/** One Dure Antigravity account's quotas (#1925). agy limits each group of
 * its models over five hours and a week, and nothing over every model, so
 * each group is a separate limit and the general meter stays empty. A group
 * at 0% is kept: it is one of the account's own limits, not a limit beside
 * one. A window whose reset has passed, or one Dure does not know, is left
 * out until the next check reads it. */
function antigravityAccountMeter(
	snapshots: readonly AntigravityUsageSnapshot[] | undefined,
	credentialId: string | undefined | null,
	nowSec: number,
): AccountUsageMeter | null {
	const snapshot = accountSnapshotForCredential(snapshots, credentialId);
	if (!snapshot) return null;
	const groups = new Map<
		string,
		{ fiveHour?: AntigravityUsageBucket; weekly?: AntigravityUsageBucket }
	>();
	for (const bucket of snapshot.buckets ?? []) {
		if (bucket.resetsAt != null && bucket.resetsAt <= nowSec) continue;
		const window =
			bucket.window === "5h"
				? "fiveHour"
				: bucket.window === "weekly"
					? "weekly"
					: null;
		if (!window) continue;
		groups.set(bucket.group, { ...groups.get(bucket.group), [window]: bucket });
	}
	const separate = [...groups].map(
		([group, { fiveHour, weekly }]): NamedLimitMeter => ({
			limitId: group,
			limitName: group,
			weeklyPct: weekly?.usedPercent ?? null,
			weeklyResetLabel: fmtReset(weekly?.resetsAt, nowSec),
			...rateLimitMeter(
				fiveHour?.usedPercent ?? null,
				weekly?.usedPercent ?? null,
				fiveHour?.resetsAt ?? null,
				weekly?.resetsAt ?? null,
				nowSec,
			),
		}),
	);
	return {
		pct: null,
		window: null,
		resetLabel: null,
		separate,
		resetWindows: [],
		unchecked: null,
	};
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
		ACCOUNT_METER_RESOLVERS[provider]?.(
			report,
			credentialId,
			dir,
			nowSec,
		) ?? null
	);
}
