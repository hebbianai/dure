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
// reached, whatever its profile lacks. One that another generation replaced
// on its host must be pinned again before anything else can be said of it
// (#1932).

import {
	isDureBackendProfileIdV1,
	isDureSshHostIdV1,
} from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import type { ObservedBackend } from "@/lib/platform/backendReleaseWatch";
import { isNewerVersion } from "@/lib/updates/version";

/** The oldest release a backend may run without the title bar warning. It is
 * a published fact, not a distance from this app: only a change that fixes a
 * backend-side security or data-loss problem raises it, to the release that
 * carries the fix. */
export const MINIMUM_BACKEND_RELEASE = "0.2.95";

export type BackendStatus = Pick<ObservedBackend, "remote"> & {
	readonly profileId: string;
} & (
		| { readonly kind: "checking" | "unreachable" | "replaced" }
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
		| { readonly kind: "behind" | "current"; readonly version: string }
	);

export function backendStatus(
	{ profile, remote, observation }: ObservedBackend,
	appVersion: string,
): BackendStatus {
	const base = { profileId: profile.id, remote };
	if (observation.state === "unreachable" || observation.state === "replaced")
		return { ...base, kind: observation.state };
	if (observation.state === "notPinned")
		return { ...base, kind: "notPinned", hostId: profile.hostId ?? null };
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
	unreachable: 3,
	behind: 4,
	current: 5,
	checking: 6,
};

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
const RELEASE_VERSION =
	/^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;

const release = (value: unknown): value is string =>
	typeof value === "string" && RELEASE_VERSION.test(value);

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

function parseStatus(value: unknown): BackendStatus | undefined {
	const entry = asRecord(value);
	const remote = parseRemote(entry?.remote);
	if (
		!entry ||
		!isDureBackendProfileIdV1(entry.profileId) ||
		remote === undefined
	)
		return undefined;
	const base = { profileId: entry.profileId, remote };
	switch (entry.kind) {
		case "checking":
		case "unreachable":
		case "replaced":
			return { ...base, kind: entry.kind };
		case "notPinned":
			return entry.hostId === null || isDureSshHostIdV1(entry.hostId)
				? { ...base, kind: "notPinned", hostId: entry.hostId }
				: undefined;
		case "outdated":
			return (entry.reason === "features" || entry.reason === "fix") &&
				(entry.version === null || release(entry.version))
				? {
						...base,
						kind: "outdated",
						reason: entry.reason,
						version: entry.version,
					}
				: undefined;
		case "behind":
		case "current":
			return release(entry.version)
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
