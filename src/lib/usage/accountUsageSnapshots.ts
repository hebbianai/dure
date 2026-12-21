/** The app's periodic account usage check, applied to the readings the usage
 * UI shows. Each provider's check keeps one snapshot per account (the last
 * success, beside the latest attempt); this module is the one place that
 * finds an account's snapshot and its limits, says how fresh it is, and lays
 * Codex's over what the session logs observed. Claude's limits come merged
 * with its statusLine collector's reading, by the reader the backend uses. */

import type {
	AccountLoginUsage,
	AccountUsageCheck,
	CodexUsageSnapshot,
} from "@/lib/ipc";
import type { ProviderUsage } from "@/lib/usage/usageMeter";
import {
	parseLoginUsage,
	type RegisteredLoginUsage,
} from "@/lib/usage/registeredLoginUsage";

/** One freshness rule for an observed usage reading, shared by the usage UI
 * and the usage-limit handoff policy so "fresh" means the same thing in both. */
export const USAGE_OBSERVATION_FRESH_FOR_SECONDS = 30 * 60;
const FRESH_FOR_SECONDS = USAGE_OBSERVATION_FRESH_FOR_SECONDS;

export function accountSnapshotForCredential<S extends AccountUsageCheck>(
	snapshots: readonly S[] | undefined,
	credentialId: string | null | undefined,
): S | undefined {
	return snapshots?.find(
		(snapshot) => snapshot.credentialId === (credentialId ?? null),
	);
}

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

/** App Server 실측 한도만 로그 기반 계정 사용량 위에 덮는다. 토큰 원장은
 * 그대로 보존하며, 실패 snapshot도 마지막 성공 rateLimits를 계속 쓴다. */
export function applyCodexSnapshot(
	usage: ProviderUsage,
	snapshot: CodexUsageSnapshot | undefined,
): ProviderUsage {
	if (!snapshot?.capturedAt || snapshot.rateLimits.length === 0) return usage;
	const general = snapshot.rateLimits.find(
		(limit) => limit.limitId === "codex",
	);
	return {
		...usage,
		usedPercent: general?.usedPercent ?? null,
		usedPercentWeekly: general?.usedPercentWeekly ?? null,
		resetsAt: general?.resetsAt ?? null,
		weeklyResetsAt: general?.weeklyResetsAt ?? null,
		usedPercentCapturedAt: snapshot.capturedAt,
		rateLimits: snapshot.rateLimits,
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
	snapshot: AccountUsageCheck | undefined,
	lastReadAt: number | null,
): UncheckedUsage | null {
	if (!snapshot?.error || !UNTIL_RENEWED.has(snapshot.error)) return null;
	if (
		lastReadAt != null &&
		snapshot.attemptedAt != null &&
		lastReadAt > snapshot.attemptedAt
	)
		return null;
	return { since: lastReadAt };
}

export type AccountSnapshotFreshness = "fresh" | "stale" | "unavailable";

export function accountSnapshotFreshness(
	snapshot: AccountUsageCheck | undefined,
	nowSec: number,
): AccountSnapshotFreshness {
	if (!snapshot?.capturedAt) return "unavailable";
	if (snapshot.error || nowSec - snapshot.capturedAt > FRESH_FOR_SECONDS)
		return "stale";
	return "fresh";
}
