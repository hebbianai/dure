import { isNewerVersion } from "@/lib/updates/version";

export interface AppUpdateReminder {
	version: string;
	firstSeenAt: number;
	shownAt?: number;
	/** The version this person had before `version`: What's new begins after it.
	 * Absent on a first install, after going back, and when nobody knows. */
	since?: string;
	/** "Dure {version} is installed" has not been on screen yet. */
	unsaid?: true;
}

function timestamp(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function versionText(value: unknown): value is string {
	return typeof value === "string" && value.trim() !== "" && value.length <= 64;
}

export function normalizeAppUpdateReminder(value: unknown): AppUpdateReminder | undefined {
	if (!value || typeof value !== "object" || Array.isArray(value)) return;
	const { version, firstSeenAt, shownAt, since, unsaid } = value as Partial<AppUpdateReminder>;
	if (!versionText(version) ||
		!timestamp(firstSeenAt) || (shownAt !== undefined && !timestamp(shownAt))) return;
	return {
		version, firstSeenAt, shownAt,
		...(versionText(since) ? { since } : {}),
		...(unsaid === true ? { unsaid } : {}),
	};
}

const DAY_MS = 24 * 60 * 60 * 1000;

/** What the record says about the change to `version`, when it differs from
 * the version that ran last. An update nobody has been told about yet keeps
 * the version its list began at. With nothing recorded, only somebody who
 * already used Dure updated. */
function changeTo(version: string, saved: AppUpdateReminder | undefined, usedBefore: boolean) {
	if (!saved) return usedBefore ? { unsaid: true as const } : {};
	if (!isNewerVersion(version, saved.version)) return {};
	return { since: (saved.unsaid && saved.since) || saved.version, unsaid: true as const };
}

/** First install and the first upgrade with this preference both start today.
 * Persist a clock correction once so tomorrow doesn't keep moving away. */
export function planAppReminder(
	saved: AppUpdateReminder | undefined,
	version: string,
	offered: string | undefined,
	now: number,
	usedBefore = false,
) {
	const firstSeenAt = saved?.version === version ? Math.min(saved.firstSeenAt, now) : now;
	const shownAt = saved?.shownAt === undefined ? undefined : Math.min(saved.shownAt, now);
	const record = saved?.version === version && saved.firstSeenAt === firstSeenAt && saved.shownAt === shownAt
		? saved
		: {
				...(saved?.version === version ? saved : changeTo(version, saved, usedBefore)),
				version, firstSeenAt, shownAt,
			};
	const dueAt = isNewerVersion(offered, version)
		? Math.max(firstSeenAt, shownAt ?? 0) + DAY_MS
		: null;
	return { record, dueAt, due: dueAt !== null && now >= dueAt };
}
