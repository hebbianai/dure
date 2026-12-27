/** Projects the recent-usage report onto the per-account observations the
 * usage-limit handoff policy consumes. Claude and Codex accounts' limits
 * come by credential id as the backend reads them (Claude's account usage
 * check, with the statusLine collector's reading when that one is newer;
 * Codex's App Server check; Antigravity's quota groups), and this is the one place that mapping lives. A reading that is absent, has no
 * capture time, or is not fresh comes back with observedAtSec null, so the
 * policy can distinguish observed headroom from an unobserved account. */

import { fullAccountWindow, quotaGroupForModel } from "../../../cli/lib/contracts/account-switch-limit.mjs";
import type { AccountUsageObservation } from "@/lib/agents/usageLimitHandoffPolicy";
import type { UsageRecentReport } from "@/lib/ipc";
import {
	accountCheckFreshness,
	accountLoginUsage,
	accountUsageCheck,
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
 * one of its accounts. */
function loginReading(
	usage: RegisteredLoginUsage | null | undefined,
	nowSec: number,
	model: string | null,
): AccountReading {
	if (!usage) return UNREAD;
	const nowMs = nowSec * 1000;
	// A full window over every model stops the account, whatever its model.
	const limit =
		fullAccountWindow(usage, null, nowMs) ?? fullAccountWindow(usage, model, nowMs);
	const groups = (usage.groupWindows ?? []).filter(
		// A window that reset since the reading says nothing now.
		({ resetsAtMs }) => resetsAtMs == null || resetsAtMs > nowMs,
	);
	const quotaGroups = [
		...new Set([...(usage.quotaGroups ?? []), ...(usage.groupWindows ?? []).map((window) => window.group)]),
	];
	const group = quotaGroupForModel(model, quotaGroups);
	// The account's room for this model is its group's fullest window.
	const groupUsed = groups
		.filter((window) => window.group === group)
		.reduce<number | null>((used, window) => Math.max(used ?? 0, window.usedPercent), null);
	const full = new Set(groups.filter((window) => window.usedPercent >= 100).map((window) => window.group));
	// A full quota group is only its models' limit where another group is
	// known to have room.
	const limitedModel =
		limit?.scope !== undefined &&
		full.has(limit.scope) &&
		groups.every((window) => full.has(window.group))
			? undefined
			: limit?.scope;
	const modelWindows = usage.modelWeekly?.map((window) => window.model) ?? [];
	const seconds = (ms: number | null | undefined) =>
		ms == null ? null : ms / 1000;
	return {
		usedPercent: usage.fiveHour?.usedPercent ?? groupUsed,
		usedPercentWeekly: usage.weekly?.usedPercent ?? null,
		resetsAtSec: earliestReset(
			seconds(usage.fiveHour?.resetsAtMs),
			seconds(usage.weekly?.resetsAtMs),
		),
		observedAtSec: seconds(usage.capturedAtMs),
		...(limit && {
			full: {
				...(limitedModel !== undefined && { model: limitedModel }),
				resetsAtMs: limit.resetsAtMs,
			},
		}),
		...(modelWindows.length > 0 && { modelWindows }),
		...(quotaGroups.length > 0 && { quotaGroups }),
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
			model: string | null,
		) => AccountReading
	>
> = {
	claude: (report, account, nowSec, model) =>
		loginReading(accountLoginUsage(report.claudeLogins, account.id), nowSec, model),
	codex: (report, account, nowSec, model) => {
		const login = accountLoginUsage(report.codexLogins, account.id);
		const reading = loginReading(login, nowSec, model);
		// A check that failed since, or is old, observed nothing current.
		return accountCheckFreshness(accountUsageCheck(login), nowSec) === "fresh"
			? reading
			: { ...reading, observedAtSec: null };
	},
	antigravity: (report, account, nowSec, model) =>
		loginReading(accountLoginUsage(report.antigravityLogins, account.id), nowSec, model),
};

export function accountUsageObservations(
	provider: Provider,
	report: UsageRecentReport | undefined,
	pool: readonly ObservedAccount[],
	nowSec: number,
	/** The model the agent runs, whose own limit may be full. */
	model: string | null = null,
): AccountUsageObservation[] {
	const read = READINGS[provider];
	return pool.map((account) => ({
		credentialId: account.id,
		// A login with no folder here is used on another host: this
		// computer's readings under the same ID describe another login.
		...(account.dir === undefined
			? loginReading(account.reading?.usage, nowSec, model)
			: read && report
				? read(report, account, nowSec, model)
				: UNREAD),
	}));
}
