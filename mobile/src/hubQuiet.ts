/**
 * When a paired computer or server has gone quiet (#2537): the relay has
 * reported `hub_computer_offline` since its last answer, and the first such
 * read is past the threshold (1 day for a server with an `account`, 3 days
 * for a computer whose laptop may sleep over a weekend).
 *
 * Nothing is ever removed by itself; Settings › Computers replaces the reach
 * line with the quiet notice, and Home shows it only when it would otherwise
 * wait forever and everything it waits for has gone quiet.
 */

import { currentLanguage, t } from "./i18n";
import type { HubRow } from "./ipc";

const DAY_MS = 24 * 60 * 60 * 1000;
export const SERVER_QUIET_MS = DAY_MS;
export const COMPUTER_QUIET_MS = 3 * DAY_MS;
export const HUB_COMPUTER_OFFLINE = "hub_computer_offline";

/** How long a hub must have been offline at the relay before it counts as gone quiet. */
function hubQuietThresholdMs(hub: Pick<HubRow, "account">): number {
	return hub.account ? SERVER_QUIET_MS : COMPUTER_QUIET_MS;
}

/**
 * The Unix ms when `hub` first went offline at the relay, if its newest read
 * also failed with `hub_computer_offline` and that first time is past the
 * hub's threshold; otherwise `undefined`.
 */
export function quietSince(
	hub: Pick<HubRow, "account" | "offline_since_unix_ms">,
	lastError: string | undefined,
	nowMs: number,
): number | undefined {
	if (lastError !== HUB_COMPUTER_OFFLINE) return undefined;
	const since = hub.offline_since_unix_ms;
	if (typeof since !== "number" || !Number.isFinite(since)) return undefined;
	return nowMs - since >= hubQuietThresholdMs(hub) ? since : undefined;
}

/** Local calendar day midnight as UTC ms, immune to DST length differences. */
function localCalendarDayUtcMs(ms: number): number {
	const date = new Date(ms);
	return Date.UTC(date.getFullYear(), date.getMonth(), date.getDate());
}

/**
 * `{day}` for the quiet notice: the weekday within the last 6 days
 * ("Tuesday", "화요일"), and the month and day before that ("December 12",
 * "12월 12일").
 */
export function formatQuietDay(
	sinceMs: number,
	nowMs: number,
	language: string = currentLanguage(),
): string {
	const diffDays = Math.round(
		(localCalendarDayUtcMs(nowMs) - localCalendarDayUtcMs(sinceMs)) / DAY_MS,
	);
	const options: Intl.DateTimeFormatOptions =
		diffDays >= 1 && diffDays <= 6
			? { weekday: "long" }
			: { month: "long", day: "numeric" };
	return new Intl.DateTimeFormat(language, options).format(new Date(sinceMs));
}

/** The translated sentence saying the hub has not answered since `{day}`. */
export function quietNotice(sinceMs: number, nowMs: number): string {
	return t("computers.quiet", { day: formatQuietDay(sinceMs, nowMs) });
}

/**
 * Keeps in-memory `hubs` in step with `hub_store.rs` (`note_read_outcome`)
 * after one read of `hubId`. `failure` is the read's error code, empty for an
 * error without one, and `undefined` when it listed. Any answer clears
 * `offline_since_unix_ms`, and a list in a newer format than this phone reads
 * is one. `hub_computer_offline` sets it and keeps an earlier one. Any other
 * failure leaves it. Returns `undefined` when nothing changed.
 */
export function withHubOfflineSince(
	hubs: readonly HubRow[],
	hubId: string,
	failure: string | undefined,
	nowMs: number,
): HubRow[] | undefined {
	const answered = failure === undefined || failure === "hub_phone_outdated";
	if (!answered && failure !== HUB_COMPUTER_OFFLINE) return undefined;
	const row = hubs.find((hub) => hub.id === hubId);
	if (!row || (row.offline_since_unix_ms == null) === answered) return undefined;
	return hubs.map((hub) =>
		hub.id === hubId ? { ...hub, offline_since_unix_ms: answered ? undefined : nowMs } : hub,
	);
}
