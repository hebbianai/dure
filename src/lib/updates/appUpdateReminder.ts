import { isNewerVersion } from "@/lib/updates/version";

export interface AppUpdateReminder {
	version: string;
	/** When the line about a newer version was last on screen or put away. It
	 * outlives an update: the day counts from here (#5740). */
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
	const { version, shownAt, since, unsaid } = value as Partial<AppUpdateReminder>;
	if (!versionText(version) || (shownAt !== undefined && !timestamp(shownAt))) return;
	return {
		version, shownAt,
		...(versionText(since) ? { since } : {}),
		...(unsaid === true ? { unsaid } : {}),
	};
}

const DAY_MS = 24 * 60 * 60 * 1000;
/** The first minutes belong to "Dure {version} is installed". */
const QUIET_START_MS = 10 * 60 * 1000;

/** What the record says about the change to `version`, when it differs from
 * the version that ran last. An update nobody has been told about yet keeps
 * the version its list began at. With nothing recorded, only somebody who
 * already used Dure updated. */
function changeTo(version: string, saved: AppUpdateReminder | undefined, usedBefore: boolean) {
	if (!saved) return usedBefore ? { unsaid: true as const } : {};
	if (!isNewerVersion(version, saved.version)) return {};
	return { since: (saved.unsaid && saved.since) || saved.version, unsaid: true as const };
}

/** The line about a newer version is due a day after it was last shown,
 * however often Dure was updated since, and never in the first minutes after
 * Dure started, `uptime` ago.
 * Persist a clock correction once so tomorrow doesn't keep moving away. */
export function planAppReminder(
	saved: AppUpdateReminder | undefined,
	version: string,
	offered: string | undefined,
	now: number,
	uptime: number,
	usedBefore = false,
) {
	const shownAt = saved?.shownAt === undefined ? undefined : Math.min(saved.shownAt, now);
	const record = saved?.version === version && saved.shownAt === shownAt
		? saved
		: {
				...(saved?.version === version ? saved : changeTo(version, saved, usedBefore)),
				version, shownAt,
			};
	const dueAt = isNewerVersion(offered, version)
		? Math.max(now + QUIET_START_MS - uptime, shownAt === undefined ? 0 : shownAt + DAY_MS)
		: null;
	return { record, dueAt, due: dueAt !== null && now >= dueAt };
}
