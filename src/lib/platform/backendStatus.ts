// The one rule for how a configured SSH backend stands against this app
// (#1751). The title bar warns only about an outdated backend; Settings →
// Backends shows every status.
//
// A backend is outdated when its profile lacks a capability this app can ask
// a backend for, or a protocol this app speaks, or when it runs a release
// below MINIMUM_BACKEND_RELEASE. A backend a few releases behind that lacks
// none of that only has an update available. One the app got no answer from
// can't be reached, whatever its profile lacks.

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
		| { readonly kind: "checking" | "unreachable" }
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
	if (observation.state === "unreachable")
		return { ...base, kind: "unreachable" };
	const version = observation.state === "reported" ? observation.version : null;
	if (profile.missingCapabilities.length > 0 || !profile.protocolSupported)
		return { ...base, kind: "outdated", reason: "features", version };
	// It lacks nothing, yet its answer had no release in it: ask again.
	if (version === null) return { ...base, kind: "checking" };
	if (isNewerVersion(MINIMUM_BACKEND_RELEASE, version))
		return { ...base, kind: "outdated", reason: "fix", version };
	return {
		...base,
		kind: isNewerVersion(appVersion, version) ? "behind" : "current",
		version,
	};
}
