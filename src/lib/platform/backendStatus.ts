// The one rule for how a configured SSH backend stands against this app
// (#1751). The title bar warns about a replaced or an outdated backend;
// Settings → Backends shows every status.
//
// A backend is outdated when its profile lacks a capability this app can ask
// a backend for, or a protocol this app speaks, or when it runs a release
// below MINIMUM_BACKEND_RELEASE. A backend a few releases behind that lacks
// none of that only has an update available. One on a newer release than the
// app is never outdated: what it lacks then is the app's to catch up with,
// and the app updates itself. One the app got no answer from can't be
// reached, whatever its profile lacks; it is gone when the server answered
// and Dure isn't installed there any more (#2245). One that another generation replaced
// on its host must be pinned again before anything else can be said of it
// (#1932). The backends watch pins it again by itself when the CLI finds the
// install this computer pinned, updated; when it finds another install or an
// older release, the status names that check (#1995). A backend whose update
// was followed that way says so until a person pins it. One whose profile
// pins no host key must be pinned again by a person, from a key they accept
// (#2232).

import {
	type FailedJumpHost,
	parseFailedJumpHost,
} from "@/lib/ipc/dureBackendJumpHost";
import { linkedHostId } from "@/lib/ipc/dureBackendProfiles";
import {
	type BackendFailingLoop,
	isBackendLoopName,
	isBackendReleaseVersion,
	MAX_BACKEND_FAILING_LOOPS,
	MAX_VALID_EPOCH_MS,
} from "@/lib/ipc/dureBackendRelease";
import { safeSourcePlace } from "@/lib/platform/errorIncident";
import {
	isDureBackendProfileIdV1,
	isDureSshHostIdV1,
} from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import type {
	BackendFailedCheck,
	ObservedBackend,
} from "@/lib/platform/backendReleaseWatch";
import { isNewerVersion } from "@/lib/updates/version";

/** The oldest release a backend may run without the title bar warning. It is
 * a published fact, not a distance from this app: only a change that fixes a
 * backend-side security or data-loss problem raises it, to the release that
 * carries the fix. */
export const MINIMUM_BACKEND_RELEASE = "0.2.95";

export type BackendStatus = Pick<ObservedBackend, "remote"> & {
	readonly profileId: string;
	/** Another computer updated the backend, and this computer pinned it
	 * again by itself: the release it was updated to, and when. A backend
	 * replaced since then, or whose profile pins no host key now, says
	 * nothing of it. */
	readonly updatedElsewhere?: {
		readonly release: string;
		readonly atMs: number;
	};
	/** Background loops on this backend that keep panicking past their longest
	 * retry delay (#5641). Absent while all loops are healthy or when the
	 * backend did not report. */
	readonly failingLoops?: readonly BackendFailingLoop[];
} & /** `gone`: the server answered, and has no Dure backend any more. */
	(
		| { readonly kind: "checking" | "gone" }
		| {
				readonly kind: "unreachable";
				/** The jump host that stopped the way there, when one did
				 * (#2458). */
				readonly jumpHost?: FailedJumpHost;
		  }
		| {
				readonly kind: "replaced";
				/** Why it was not pinned again by itself; absent while that is
				 * still to be tried, or when it could not be. */
				readonly failedCheck?: BackendFailedCheck;
		  }
		| {
				/** Its profile pins no host key (#2232). */
				readonly kind: "notPinned";
				/** The SSH Host the profile is linked to, which pinning it again
				 * asks about; null for a profile pinned before links. */
				readonly hostId: string | null;
		  }
		| {
				readonly kind: "outdated";
				/** `features`: it lacks something this app asks for. `fix`: it runs
				 * a release below MINIMUM_BACKEND_RELEASE. */
				readonly reason: "features" | "fix";
				/** Null when it did not report its release. */
				readonly version: string | null;
		  }
		| {
				/** It can't change anything until the older one it replaced ends. */
				readonly kind: "waiting";
				readonly sinceMs: number;
				/** The older one's release, when it is known. */
				readonly previousRelease: string | null;
				readonly version: string;
		  }
		| { readonly kind: "behind" | "current"; readonly version: string }
	);

export function backendStatus(
	{ profile, remote, observation, failedCheck, gone }: ObservedBackend,
	appVersion: string,
): BackendStatus {
	if (observation.state === "replaced")
		return {
			profileId: profile.id,
			remote,
			kind: "replaced",
			...(failedCheck && { failedCheck }),
		};
	// It must be pinned again too, by a person: what it was updated to says
	// nothing now.
	if (observation.state === "notPinned")
		return {
			profileId: profile.id,
			remote,
			kind: "notPinned",
			hostId: linkedHostId(profile) ?? null,
		};
	// What it was updated to says nothing of a backend that isn't there.
	if (gone) return { profileId: profile.id, remote, kind: "gone" };
	const followed = profile.lastAutomaticRepin;
	const failingLoops =
		observation.state === "reported" && observation.failingLoops?.length
			? observation.failingLoops
			: undefined;
	const base = {
		profileId: profile.id,
		remote,
		...(followed && {
			updatedElsewhere: { release: followed.toRelease, atMs: followed.atMs },
		}),
		...(failingLoops && { failingLoops }),
	};
	if (observation.state === "unreachable") {
		const { jumpHost } = observation;
		return { ...base, kind: "unreachable", ...(jumpHost && { jumpHost }) };
	}
	if (observation.state === "reported" && observation.waitsForPrevious?.long)
		return {
			...base,
			kind: "waiting",
			sinceMs: observation.waitsForPrevious.sinceMs,
			previousRelease: observation.waitsForPrevious.release,
			version: observation.version,
		};
	const version = observation.state === "reported" ? observation.version : null;
	if (version !== null && !isNewerVersion(appVersion, version))
		return { ...base, kind: "current", version };
	if (profile.missingCapabilities.length > 0 || !profile.protocolSupported)
		return { ...base, kind: "outdated", reason: "features", version };
	// It lacks nothing, yet its answer had no release in it: ask again.
	if (version === null) return { ...base, kind: "checking" };
	return isNewerVersion(MINIMUM_BACKEND_RELEASE, version)
		? { ...base, kind: "outdated", reason: "fix", version }
		: { ...base, kind: "behind", version };
}

/** Which statuses need the person first; "Checking…" settles by itself. */
const ATTENTION_ORDER: Record<BackendStatus["kind"], number> = {
	outdated: 0,
	replaced: 1,
	notPinned: 2,
	gone: 3,
	unreachable: 4,
	waiting: 5,
	behind: 6,
	current: 7,
	checking: 8,
};

/** Whether Settings → Backends says the backend of profile `profileId` is gone:
 * its row's own answer, not another check (#2245). */
export const saidGone =
	(profileId: string | undefined) =>
	({ backends }: { readonly backends: readonly BackendStatus[] }): boolean =>
		backends.some(
			(backend) => backend.profileId === profileId && backend.kind === "gone",
		);

/** Whether Settings → Backends says the backend of profile `profileId`
 * reaches nothing: it can't be reached, it is gone, or its profile pins no
 * host key, which reaches nothing either. */
export const saidUnreachable =
	(profileId: string | undefined) =>
	({ backends }: { readonly backends: readonly BackendStatus[] }): boolean =>
		backends.some(
			(backend) =>
				backend.profileId === profileId &&
				(backend.kind === "unreachable" || backend.kind === "gone" || backend.kind === "notPinned"),
		);

/** Backends in the order a person deals with them: by status, then by name,
 * so the order stays the same from pass to pass. */
export function backendsByAttention(
	backends: readonly BackendStatus[],
): BackendStatus[] {
	return [...backends].sort(
		(left, right) =>
			ATTENTION_ORDER[left.kind] - ATTENTION_ORDER[right.kind] ||
			(left.profileId < right.profileId
				? -1
				: left.profileId > right.profileId
					? 1
					: 0),
	);
}

const MAX_BACKENDS = 32;

/** The note another window published, or null when it published none, or
 * undefined when it does not read whole. */
function parseUpdatedElsewhere(
	value: unknown,
): BackendStatus["updatedElsewhere"] | null | undefined {
	if (value === undefined) return null;
	const note = asRecord(value);
	return note &&
		Object.keys(note).length === 2 &&
		isBackendReleaseVersion(note.release) &&
		Number.isSafeInteger(note.atMs) &&
		Number(note.atMs) > 0
		? { release: note.release, atMs: Number(note.atMs) }
		: undefined;
}

/** The check another window published, or null when it published none, or
 * undefined when it does not read whole. */
function parseFailedCheck(
	value: unknown,
): BackendFailedCheck | null | undefined {
	if (value === undefined) return null;
	const failed = asRecord(value);
	const keys = failed ? Object.keys(failed).length : 0;
	if (failed?.check === "otherInstall" && keys === 1)
		return { check: "otherInstall" };
	if (failed?.check !== "olderRelease") return undefined;
	if (keys === 1) return { check: "olderRelease" };
	const releases = asRecord(failed.releases);
	return keys === 2 &&
		releases &&
		Object.keys(releases).length === 2 &&
		isBackendReleaseVersion(releases.running) &&
		isBackendReleaseVersion(releases.pinned)
		? {
				check: "olderRelease",
				releases: { running: releases.running, pinned: releases.pinned },
			}
		: undefined;
}

function parseRemote(value: unknown): BackendStatus["remote"] | undefined {
	if (value === null) return null;
	const remote = asRecord(value);
	const text = (field: unknown) =>
		typeof field === "string" && field.length > 0 && field.length <= 512;
	return remote &&
		text(remote.host) &&
		text(remote.user) &&
		Number.isInteger(remote.port) &&
		Number(remote.port) >= 1 &&
		Number(remote.port) <= 65_535
		? {
				host: remote.host as string,
				port: remote.port as number,
				user: remote.user as string,
			}
		: undefined;
}

/** Failing loops another window published, or null when none, or undefined
 * when the list does not read whole. */
function parseMirroredFailingLoops(
	value: unknown,
): readonly BackendFailingLoop[] | null | undefined {
	if (value === undefined) return null;
	if (
		!Array.isArray(value) ||
		value.length === 0 ||
		value.length > MAX_BACKEND_FAILING_LOOPS
	) {
		return undefined;
	}
	const loops: BackendFailingLoop[] = [];
	const seen = new Set<string>();
	for (const item of value) {
		const record = asRecord(item);
		if (!record || Object.keys(record).length !== 3) return undefined;
		const loop = record.loop;
		if (!isBackendLoopName(loop) || seen.has(loop)) {
			return undefined;
		}
		const place =
			record.place === null ? null : safeSourcePlace(record.place);
		if (record.place !== null && place === null) return undefined;
		const rawSince = record.sinceMs;
		const sinceMs =
			rawSince === null
				? null
				: typeof rawSince === "number" &&
						Number.isSafeInteger(rawSince) &&
						rawSince > 0 &&
						rawSince <= MAX_VALID_EPOCH_MS
					? rawSince
					: undefined;
		if (sinceMs === undefined) return undefined;
		seen.add(loop);
		loops.push({ loop, place, sinceMs });
	}
	return loops;
}

function parseStatus(value: unknown): BackendStatus | undefined {
	const entry = asRecord(value);
	const remote = parseRemote(entry?.remote);
	const updatedElsewhere = parseUpdatedElsewhere(entry?.updatedElsewhere);
	const failingLoops = parseMirroredFailingLoops(entry?.failingLoops);
	if (
		!entry ||
		!isDureBackendProfileIdV1(entry.profileId) ||
		remote === undefined ||
		updatedElsewhere === undefined ||
		failingLoops === undefined
	)
		return undefined;
	const base = {
		profileId: entry.profileId,
		remote,
		...(updatedElsewhere && { updatedElsewhere }),
		...(failingLoops && { failingLoops }),
	};
	switch (entry.kind) {
		case "checking":
			return failingLoops ? undefined : { ...base, kind: "checking" };
		case "unreachable": {
			if (failingLoops) return undefined;
			if (entry.jumpHost === undefined) return { ...base, kind: "unreachable" };
			const jumpHost = parseFailedJumpHost(entry.jumpHost);
			return jumpHost && { ...base, kind: "unreachable", jumpHost };
		}
		case "gone":
			return updatedElsewhere || failingLoops
				? undefined
				: { ...base, kind: "gone" };
		case "replaced": {
			const failedCheck = parseFailedCheck(entry.failedCheck);
			if (failedCheck === undefined || updatedElsewhere || failingLoops)
				return undefined;
			return { ...base, kind: "replaced", ...(failedCheck && { failedCheck }) };
		}
		case "notPinned":
			return !updatedElsewhere &&
				!failingLoops &&
				(entry.hostId === null || isDureSshHostIdV1(entry.hostId))
				? { ...base, kind: "notPinned", hostId: entry.hostId }
				: undefined;
		case "outdated":
			return (entry.reason === "features" || entry.reason === "fix") &&
				(entry.version === null || isBackendReleaseVersion(entry.version)) &&
				!(entry.version === null && failingLoops)
				? {
						...base,
						kind: "outdated",
						reason: entry.reason,
						version: entry.version,
					}
				: undefined;
		case "waiting":
			return isBackendReleaseVersion(entry.version) &&
				Number.isSafeInteger(entry.sinceMs) &&
				(entry.previousRelease === null ||
					isBackendReleaseVersion(entry.previousRelease))
				? {
						...base,
						kind: "waiting",
						sinceMs: Number(entry.sinceMs),
						previousRelease: entry.previousRelease,
						version: entry.version,
					}
				: undefined;
		case "behind":
		case "current":
			return isBackendReleaseVersion(entry.version)
				? { ...base, kind: entry.kind, version: entry.version }
				: undefined;
		default:
			return undefined;
	}
}

/** Statuses another window published, or undefined unless all of them read
 * whole. */
export function parseBackendStatuses(
	payload: unknown,
): BackendStatus[] | undefined {
	if (!Array.isArray(payload) || payload.length > MAX_BACKENDS)
		return undefined;
	const statuses = payload.map(parseStatus);
	return statuses.every((status) => status !== undefined)
		? (statuses as BackendStatus[])
		: undefined;
}
