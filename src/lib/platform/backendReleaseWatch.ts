// Which configured backends run an older Dure release than this app (#1136).
// A backend is updated on its own host and keeps its release's bugs until it
// is, whatever version the computers that use it run (#1133).
//
// Each profile's backend is asked once per route revision. The revision covers
// the backend's generation, which changes whenever the backend is replaced, so
// an answer stays true until then. A backend that could not be asked is asked
// again with the backoff every backend profile request uses.

import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
import {
	type DureBackendReleaseObservation,
	observeDureBackendRelease,
} from "@/lib/ipc/dureBackendRelease";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { isNewerVersion } from "@/lib/updates/version";

export interface OlderBackendRelease {
	readonly profileId: string;
	/** Null when the backend predates the release report. */
	readonly version: string | null;
	readonly appVersion: string;
}

/** Null unless the backend runs an older release than `appVersion`. A backend
 * that does not report its release predates every app that asks. */
export function olderBackendRelease(
	profileId: string,
	observation: DureBackendReleaseObservation,
	appVersion: string,
): OlderBackendRelease | null {
	if (observation.state === "unreported") {
		return { profileId, version: null, appVersion };
	}
	return observation.state === "reported" &&
		isNewerVersion(appVersion, observation.version)
		? { profileId, version: observation.version, appVersion }
		: null;
}

export interface BackendReleaseRuntime {
	profileIds(): Promise<readonly string[]>;
	authority(profileId: string): Promise<DureBackendRouteAuthorityV1>;
	observe(
		authority: DureBackendRouteAuthorityV1,
	): Promise<DureBackendReleaseObservation>;
	now(): number;
}

const nativeRuntime: BackendReleaseRuntime = {
	profileIds: async () =>
		(await listDureBackendProfiles()).map((profile) => profile.id),
	authority: (profileId) => resolveSelectedDureBackendRouteAuthority(profileId),
	observe: (authority) => observeDureBackendRelease(authority),
	now: () => Date.now(),
};

interface Observed {
	readonly revision: string;
	readonly observation: DureBackendReleaseObservation;
	readonly failures: number;
	readonly retryAt: number;
}

/** Returns the check: every configured backend older than `appVersion`, in
 * catalog order. Overlapping calls share one pass. */
export function createBackendReleaseTracker(
	runtime: BackendReleaseRuntime = nativeRuntime,
): (appVersion: string) => Promise<readonly OlderBackendRelease[]> {
	const observed = new Map<string, Observed>();
	let pass: Promise<readonly OlderBackendRelease[]> | undefined;

	async function observe(
		profileId: string,
	): Promise<DureBackendReleaseObservation> {
		let authority: DureBackendRouteAuthorityV1;
		try {
			authority = await runtime.authority(profileId);
		} catch {
			observed.delete(profileId);
			return { state: "unknown" };
		}
		const previous = observed.get(profileId);
		const current =
			previous?.revision === authority.revision ? previous : undefined;
		if (
			current &&
			(current.observation.state !== "unknown" ||
				current.retryAt > runtime.now())
		) {
			return current.observation;
		}
		const observation = await runtime.observe(authority);
		const failures =
			observation.state === "unknown" ? (current?.failures ?? 0) + 1 : 0;
		observed.set(profileId, {
			revision: authority.revision,
			observation,
			failures,
			retryAt: runtime.now() + backendFeedRetryDelayMs(failures),
		});
		return observation;
	}

	async function check(appVersion: string) {
		const profileIds = await runtime
			.profileIds()
			.catch((): readonly string[] => []);
		for (const profileId of observed.keys()) {
			if (!profileIds.includes(profileId)) observed.delete(profileId);
		}
		const observations = await Promise.all(profileIds.map(observe));
		return profileIds.flatMap(
			(profileId, index) =>
				olderBackendRelease(profileId, observations[index], appVersion) ?? [],
		);
	}

	return (appVersion) => {
		pass ??= check(appVersion).finally(() => {
			pass = undefined;
		});
		return pass;
	};
}
