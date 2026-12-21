/** Projects the recent-usage report onto the per-account observations the
 * usage-limit handoff policy consumes. Readings differ per provider — Claude
 * accounts' limits by credential id as the backend reads them (the account
 * usage check, with the statusLine collector's reading when that one is
 * newer); Codex readings by credential id from the app-server poller — and
 * this is the one place that mapping lives. A reading that is absent, has no
 * capture time, or is not fresh comes back with observedAtSec null, so the
 * policy can distinguish observed headroom from an unobserved account. */

import type { AccountUsageObservation } from "@/lib/agents/usageLimitHandoffPolicy";
import type { UsageRecentReport } from "@/lib/ipc";
import {
	accountLoginUsage,
	accountSnapshotForCredential,
	accountSnapshotFreshness,
} from "@/lib/usage/accountUsageSnapshots";
import type {
	RegisteredLoginReading,
	RegisteredLoginUsage,
} from "@/lib/usage/registeredLoginUsage";
import type { AccountProfile, Provider } from "@/types";

function earliestReset(
	...candidates: readonly (number | null | undefined)[]
): number | null {
	const known = candidates.filter(
		(value): value is number => typeof value === "number",
	);
	return known.length === 0 ? null : Math.min(...known);
}

type AccountReading = Omit<AccountUsageObservation, "credentialId">;

/** An account by its credential ID and, for one of this computer's accounts,
 * its profile directory. A login a remote backend registered has none here,
 * and carries what that backend observed of it, if it was read. */
type ObservedAccount = Pick<AccountProfile, "id"> & {
	readonly dir?: string;
	readonly reading?: RegisteredLoginReading;
};

const UNREAD: AccountReading = {
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAtSec: null,
	observedAtSec: null,
};

/** A login's limits as a reader of its host's usage caches served them: a
 * remote backend for one of its logins, or this computer's usage report for
 * one of its Claude accounts. */
function loginReading(usage: RegisteredLoginUsage | null | undefined): AccountReading {
	if (!usage) return UNREAD;
	const seconds = (ms: number | null | undefined) =>
		ms == null ? null : ms / 1000;
	return {
		usedPercent: usage.fiveHour?.usedPercent ?? null,
		usedPercentWeekly: usage.weekly?.usedPercent ?? null,
		resetsAtSec: earliestReset(
			seconds(usage.fiveHour?.resetsAtMs),
			seconds(usage.weekly?.resetsAtMs),
		),
		observedAtSec: seconds(usage.capturedAtMs),
	};
}

/** One reader per provider that reports usage at all: a table, so adding a
 * provider is an entry here and nothing else, and a provider absent from it
 * reports nothing rather than a wrong reading. */
const READINGS: Partial<
	Record<
		Provider,
		(
			report: UsageRecentReport,
			account: ObservedAccount,
			nowSec: number,
		) => AccountReading
	>
> = {
	claude: (report, account) =>
		loginReading(accountLoginUsage(report.claudeLogins, account.id)),
	codex: (report, account, nowSec) => {
		const snapshot = accountSnapshotForCredential(
			report.codexAccountSnapshots,
			account.id,
		);
		const general = snapshot?.rateLimits.find(
			(limit) => limit.limitId === "codex",
		);
		const fresh = accountSnapshotFreshness(snapshot, nowSec) === "fresh";
		return {
			usedPercent: general?.usedPercent ?? null,
			usedPercentWeekly: general?.usedPercentWeekly ?? null,
			resetsAtSec: earliestReset(general?.resetsAt, general?.weeklyResetsAt),
			observedAtSec: fresh ? (snapshot?.capturedAt ?? null) : null,
		};
	},
};

export function accountUsageObservations(
	provider: Provider,
	report: UsageRecentReport | undefined,
	pool: readonly ObservedAccount[],
	nowSec: number,
): AccountUsageObservation[] {
	const read = READINGS[provider];
	return pool.map((account) => ({
		credentialId: account.id,
		// A login with no folder here is used on another host: this
		// computer's readings under the same ID describe another login.
		...(account.dir === undefined
			? loginReading(account.reading?.usage)
			: read && report
				? read(report, account, nowSec)
				: UNREAD),
	}));
}
