/** Projects the recent-usage report onto the per-account observations the
 * usage-limit handoff policy consumes. Keys differ per provider — Claude
 * readings come from the account usage check by credential id and from the
 * statusLine collector by profile directory leaf, the newer of the two;
 * Codex readings by credential id from the app-server poller — and this is
 * the one place that mapping lives. A reading that is absent, has no
 * capture time, or is not fresh comes back with observedAtSec null, so the
 * policy can distinguish observed headroom from an unobserved account. */

import type { AccountUsageObservation } from "@/lib/agents/usageLimitHandoffPolicy";
import type { UsageRecentReport } from "@/lib/ipc";
import { claudeAccountUsage } from "@/lib/usage/accountUsageMeter";
import {
	accountSnapshotForCredential,
	accountSnapshotFreshness,
} from "@/lib/usage/accountUsageSnapshots";
import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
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

/** What a remote backend observed of one of its logins on its host. */
function registeredLoginReading(
	reading: RegisteredLoginReading | undefined,
): AccountReading {
	const usage = reading?.usage;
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
	claude: (report, account, nowSec) => {
		const usage = claudeAccountUsage(
			report.claudeAccounts,
			report.claudeAccountSnapshots,
			account.id,
			account.dir,
			nowSec,
		)?.usage;
		return {
			usedPercent: usage?.usedPercent ?? null,
			usedPercentWeekly: usage?.usedPercentWeekly ?? null,
			resetsAtSec: earliestReset(usage?.resetsAt, usage?.weeklyResetsAt),
			observedAtSec: usage?.usedPercentCapturedAt ?? null,
		};
	},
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
			? registeredLoginReading(account.reading)
			: read && report
				? read(report, account, nowSec)
				: UNREAD),
	}));
}
