/** The app's periodic account usage check, applied to the readings the usage
 * UI shows. The usage report serves each account as the backend's reader
 * reads it: its limits, which reading they are, and how the latest check
 * went. This module is the one place that finds an account's served login
 * and its check and says how fresh it is. */

import type { AccountLoginUsage, UsageRecentReport } from "@/lib/ipc";
import type { UsageRefreshProvider } from "@/lib/usage/recentUsageClient";
import {
	parseLoginUsage,
	type RegisteredLoginUsage,
} from "@/lib/usage/registeredLoginUsage";

/** One freshness rule for an observed usage reading, shared by the usage UI
 * and the usage-limit handoff policy so "fresh" means the same thing in both. */
export const USAGE_OBSERVATION_FRESH_FOR_SECONDS = 30 * 60;
const FRESH_FOR_SECONDS = USAGE_OBSERVATION_FRESH_FOR_SECONDS;

/** One account's limits as the usage report serves them, read as the
 * backend reads them; null when nothing describes the account. */
export function accountLoginUsage(
	logins: readonly AccountLoginUsage[] | undefined,
	credentialId: string | null | undefined,
): RegisteredLoginUsage | null {
	const login = logins?.find(
		(entry) => entry.credentialId === (credentialId ?? null),
	);
	return login ? parseLoginUsage(login.usage) : null;
}

/** The app's account usage check of one account, as its served login says,
 * in epoch seconds: when the check last read it (null when it never did, or
 * the limits shown are a newer reading's), and when its latest attempt was
 * and the error it failed with. Undefined when the check has not tried it. */
export interface AccountUsageCheck {
	capturedAt: number | null;
	attemptedAt: number | null;
	error: string | null;
}

/** Where a usage report keeps each provider's accounts as it serves them. */
export const SERVED_LOGINS: Record<
	UsageRefreshProvider,
	(report: UsageRecentReport) => readonly AccountLoginUsage[] | undefined
> = {
	claude: (report) => report.claudeLogins,
	codex: (report) => report.codexLogins,
	antigravity: (report) => report.antigravityLogins,
	grok: (report) => report.grokLogins,
};

/** Whether a report holds a reading of any of a provider's accounts. */
export function hasAccountReading(
	report: UsageRecentReport | null,
	provider: UsageRefreshProvider,
): boolean {
	const logins = (report && SERVED_LOGINS[provider](report)) ?? [];
	return logins.some(
		(login) => parseLoginUsage(login.usage)?.capturedAtMs != null,
	);
}

/** When the account usage check last tried any of a provider's accounts in
 * a report, in epoch seconds; null when it never did. */
export function providerLastCheckAt(
	report: UsageRecentReport,
	provider: UsageRefreshProvider,
): number | null {
	let newest: number | null = null;
	for (const login of SERVED_LOGINS[provider](report) ?? []) {
		const at = accountUsageCheck(parseLoginUsage(login.usage))?.attemptedAt;
		if (at != null && (newest === null || at > newest)) newest = at;
	}
	return newest;
}

export function accountUsageCheck(
	login: RegisteredLoginUsage | null,
): AccountUsageCheck | undefined {
	const capturedAt =
		login?.source === "check" && login.capturedAtMs != null
			? login.capturedAtMs / 1000
			: null;
	const attempt = login?.lastCheck ?? null;
	if (capturedAt === null && !attempt) return undefined;
	return {
		capturedAt,
		attemptedAt: attempt ? attempt.checkedAtMs / 1000 : null,
		error: attempt?.error ?? null,
	};
}

/** A window of the check's last reading whose reset has passed. The
 * account's use started over then and no reading since says how much, so it
 * carries when it reset and never a share used. `general` marks the 5-hour
 * and weekly windows over every model; `name` is the model a model's own
 * window limits, null otherwise: a window Dure does not know is shown by a
 * label of its own, never by the response's identifier. */
export interface ResetWindow {
	id: string;
	general: boolean;
	name: string | null;
	window: "5h" | "weekly" | null;
	resetAt: number;
}

/** The reset windows a view lists beside the general windows it still
 * reads currently: a general one only while no current reading of it is
 * left, and the weekly alone once both reset, since the weekly window is the
 * budget an idle account waits on; every separate one. */
export function shownResetWindows(
	resets: readonly ResetWindow[],
	current: { fiveHour: boolean; weekly: boolean },
): ResetWindow[] {
	const general = resets.filter(
		(reset) =>
			reset.general &&
			!(reset.window === "5h" ? current.fiveHour : current.weekly),
	);
	const weekly = general.find((reset) => reset.window === "weekly");
	return [
		...(weekly ? [weekly] : general),
		...resets.filter((reset) => !reset.general),
	];
}

/** Check failures that last until the provider renews the account's login:
 * the next time the account is used, or when the app asks it to. */
const UNTIL_RENEWED: ReadonlySet<string> = new Set([
	"claude_usage_login_expired",
]);

/** The check cannot read the account until its login is renewed.
 * `since` is when its usage was last read, by the check or another reader
 * (null when never). Null while the check runs, and when a reading after
 * the failed attempt shows the account was used since. */
export interface UncheckedUsage {
	since: number | null;
}

export function uncheckedUsage(
	check: AccountUsageCheck | undefined,
	lastReadAt: number | null,
): UncheckedUsage | null {
	if (!check?.error || !UNTIL_RENEWED.has(check.error)) return null;
	if (
		lastReadAt != null &&
		check.attemptedAt != null &&
		lastReadAt > check.attemptedAt
	)
		return null;
	return { since: lastReadAt };
}

export function accountCheckFreshness(
	check: AccountUsageCheck | undefined,
	nowSec: number,
): "fresh" | "stale" | "unavailable" {
	if (!check?.capturedAt) return "unavailable";
	if (check.error || nowSec - check.capturedAt > FRESH_FOR_SECONDS)
		return "stale";
	return "fresh";
}
