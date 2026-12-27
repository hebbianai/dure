import { isNewerVersion } from "@/lib/updates/version";

export interface AppUpdateReminder {
	version: string;
	firstSeenAt: number;
	shownAt?: number;
}

function timestamp(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

export function normalizeAppUpdateReminder(value: unknown): AppUpdateReminder | undefined {
	if (!value || typeof value !== "object" || Array.isArray(value)) return;
	const { version, firstSeenAt, shownAt } = value as Partial<AppUpdateReminder>;
	if (typeof version !== "string" || !version.trim() || version.length > 64 ||
		!timestamp(firstSeenAt) || (shownAt !== undefined && !timestamp(shownAt))) return;
	return { version, firstSeenAt, shownAt };
}

const DAY_MS = 24 * 60 * 60 * 1000;

/** First install and the first upgrade with this preference both start today.
 * Persist a clock correction once so tomorrow doesn't keep moving away. */
export function planAppReminder(
	saved: AppUpdateReminder | undefined,
	version: string,
	offered: string | undefined,
	now: number,
	closedAt?: number,
) {
	const firstSeenAt = saved?.version === version ? Math.min(saved.firstSeenAt, now) : now;
	const shownAt = saved?.shownAt === undefined ? undefined : Math.min(saved.shownAt, now);
	const record = saved?.version === version && saved.firstSeenAt === firstSeenAt && saved.shownAt === shownAt
		? saved
		: { version, firstSeenAt, shownAt };
	let dueAt = isNewerVersion(offered, version)
		? Math.max(firstSeenAt, shownAt ?? 0) + DAY_MS
		: null;
	// A line left up for days can be closed too. Skip elapsed reminders in
	// this window, keeping the daily boundary anchored to the actual showing.
	if (dueAt !== null && closedAt !== undefined && dueAt <= closedAt && closedAt <= now) {
		dueAt += (1 + Math.floor((closedAt - dueAt) / DAY_MS)) * DAY_MS;
	}
	return { record, dueAt, due: dueAt !== null && now >= dueAt };
}
