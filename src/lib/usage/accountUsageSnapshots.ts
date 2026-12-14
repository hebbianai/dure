/** The app's periodic account usage check, applied to the readings the usage
 * UI shows. Each provider's check keeps one snapshot per account (the last
 * success, beside the latest attempt); this module is the one place that
 * finds an account's snapshot, says how fresh it is, and lays it over what
 * the session logs or the statusLine collector observed. */

import type {
	AccountUsageCheck,
	ClaudeUsageSnapshot,
	ClaudeUsageWindow,
	CodexUsageSnapshot,
} from "@/lib/ipc";
import {
	fmtReset,
	type NamedLimitMeter,
	type ProviderUsage,
} from "@/lib/usage/usageMeter";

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

/** Whether the Claude check's last success describes the account's 5-hour
 * and weekly windows better than the statusLine reading captured at
 * `statusLineCapturedAt`: the newer of the two wins, a tie goes to the check.
 * The control plane applies the same rule and serves its result to
 * `dure recovery get claude`. */
export function claudeCheckIsNewer(
	snapshot: ClaudeUsageSnapshot | undefined,
	statusLineCapturedAt: number | null | undefined,
): snapshot is ClaudeUsageSnapshot & { capturedAt: number } {
	if (!snapshot?.capturedAt) return false;
	return statusLineCapturedAt == null || snapshot.capturedAt >= statusLineCapturedAt;
}

/** The server's meter kinds for the windows over every model, as its
 * `limits` rows name them; a reading keeps such a row as an `other` window
 * under that name. The server says to classify a row on its kind, never on
 * a label. */
const GENERAL_METER_KINDS: ReadonlyMap<string, "fiveHour" | "weekly"> = new Map(
	[
		["session", "fiveHour"],
		["weekly_all", "weekly"],
	],
);

/** The check's windows, each window over every model once: a row the
 * server names as one of them is that window, and the response's own report
 * of it, which the reading lists first, wins. */
function claudeWindows(snapshot: ClaudeUsageSnapshot): ClaudeUsageWindow[] {
	const general = new Set<string>();
	return snapshot.windows.flatMap((window) => {
		const kind =
			window.kind === "other"
				? (GENERAL_METER_KINDS.get(window.id) ?? "other")
				: window.kind;
		if (kind === "fiveHour" || kind === "weekly") {
			if (general.has(kind)) return [];
			general.add(kind);
		}
		return [{ ...window, kind }];
	});
}

/** A window of the check that still describes current use: one whose reset
 * has passed since the capture no longer does. */
function currentWindows(
	snapshot: ClaudeUsageSnapshot | undefined,
	nowSec: number,
) {
	if (!snapshot?.capturedAt) return [];
	return claudeWindows(snapshot).filter(
		(window) =>
			Number.isFinite(window.usedPercent) &&
			(window.resetsAt == null || window.resetsAt > nowSec),
	);
}

/** The Claude check's 5-hour and weekly windows over every model laid over
 * the statusLine reading, when the check is the newer of the two. Tokens
 * stay as the session logs counted them. */
export function applyClaudeSnapshot(
	usage: ProviderUsage,
	snapshot: ClaudeUsageSnapshot | undefined,
	nowSec: number,
): ProviderUsage {
	if (!claudeCheckIsNewer(snapshot, usage.usedPercentCapturedAt)) return usage;
	const windows = currentWindows(snapshot, nowSec);
	const general = (kind: "fiveHour" | "weekly") =>
		windows.find((window) => window.kind === kind);
	return {
		...usage,
		usedPercent: general("fiveHour")?.usedPercent ?? null,
		usedPercentWeekly: general("weekly")?.usedPercent ?? null,
		resetsAt: general("fiveHour")?.resetsAt ?? null,
		weeklyResetsAt: general("weekly")?.resetsAt ?? null,
		usedPercentCapturedAt: snapshot.capturedAt,
	};
}

/** The Claude check's windows beyond the two over every model: each model's
 * own weekly window, then windows Dure does not know, with no name to show
 * (the response's identifier is not one). Only the check reports them; a
 * failed check keeps the last ones. */
export function claudeSeparateMeters(
	snapshot: ClaudeUsageSnapshot | undefined,
	nowSec: number,
): NamedLimitMeter[] {
	return currentWindows(snapshot, nowSec).flatMap(
		(window): NamedLimitMeter[] => {
			const resetLabel = fmtReset(window.resetsAt, nowSec);
			if (window.kind === "modelWeekly") {
				return [
					{
						limitId: window.id,
						limitName: window.model,
						pct: window.usedPercent,
						window: "weekly",
						resetLabel,
						weeklyPct: window.usedPercent,
						weeklyResetLabel: resetLabel,
					},
				];
			}
			if (window.kind === "other") {
				return [
					{
						limitId: window.id,
						limitName: null,
						pct: window.usedPercent,
						window: null,
						resetLabel,
						weeklyPct: null,
						weeklyResetLabel: null,
					},
				];
			}
			return [];
		},
	);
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

/** The check's windows that have reset since its last reading.
 * `generalReadAt` is when the 5-hour and weekly windows were last read, by
 * the check or the statusLine collector: a newer reading describes them
 * instead, so the check's general resets count only while it is the newest.
 * A separate window counts only when it was in use at the reading: one at
 * 0% says no more after its reset than before it. */
export function claudeResetWindows(
	snapshot: ClaudeUsageSnapshot | undefined,
	nowSec: number,
	generalReadAt: number | null,
): ResetWindow[] {
	if (!snapshot?.capturedAt) return [];
	const newest = claudeCheckIsNewer(snapshot, generalReadAt);
	return claudeWindows(snapshot).flatMap((window): ResetWindow[] => {
		if (window.resetsAt == null || window.resetsAt > nowSec) return [];
		const general = window.kind === "fiveHour" || window.kind === "weekly";
		if (general ? !newest : !(window.usedPercent > 0)) return [];
		return [
			{
				id: window.id,
				general,
				name: window.model,
				window:
					window.kind === "fiveHour"
						? "5h"
						: window.kind === "other"
							? null
							: "weekly",
				resetAt: window.resetsAt,
			},
		];
	});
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
