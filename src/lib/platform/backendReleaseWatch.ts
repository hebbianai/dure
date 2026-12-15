// What each configured backend answers about its Dure release (#1136,
// #1751). A backend runs the release last activated on its host and keeps
// that release's bugs until a newer one is, whatever version the computers
// that use it run (#1133).
//
// A backend's release cannot change before its profile's route revision does:
// the revision covers the backend's generation, which changes whenever the
// backend is replaced. So a backend that answered is asked again only every
// few minutes, to learn whether it still answers. One that could not be asked,
// or did not answer, is asked again with the backoff every backend profile
// request uses.

import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import type { SshBackendPresentationTarget } from "@/lib/cli/backendPresentationTarget";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	type DureBackendProfileSummary,
	listDureBackendProfiles,
} from "@/lib/ipc/dureBackendProfiles";
import {
	type DureBackendReleaseObservation,
	failedReleaseObservation,
	observeDureBackendRelease,
} from "@/lib/ipc/dureBackendRelease";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

export interface ObservedBackend {
	readonly profile: DureBackendProfileSummary;
	/** Where the profile reaches its backend; null when its route could not be
	 * read. */
	readonly remote: SshBackendPresentationTarget["remote"] | null;
	readonly observation: DureBackendReleaseObservation;
}

export interface BackendReleaseRuntime {
	profiles(): Promise<readonly DureBackendProfileSummary[]>;
	authority(profileId: string): Promise<DureBackendRouteAuthorityV1>;
	observe(
		authority: DureBackendRouteAuthorityV1,
	): Promise<DureBackendReleaseObservation>;
	now(): number;
}

const nativeRuntime: BackendReleaseRuntime = {
	profiles: listDureBackendProfiles,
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

const ANSWERED_RECHECK_MS = 5 * 60_000;

/** Whether the backend answered, with or without its release. */
const answered = ({ state }: DureBackendReleaseObservation) =>
	state === "reported" || state === "unreported";

/** Every configured backend, in catalog order, with what it answered. With
 * `anew`, each is asked whatever it answered before. */
export type BackendReleaseCheck = (
	anew?: boolean,
) => Promise<readonly ObservedBackend[]>;

/** Returns the check. Overlapping calls share one pass; one that asks anew
 * makes its own after the pass under way, which may hold the old answer. */
export function createBackendReleaseTracker(
	runtime: BackendReleaseRuntime = nativeRuntime,
): BackendReleaseCheck {
	const observed = new Map<string, Observed>();
	let pass: Promise<readonly ObservedBackend[]> | undefined;

	async function observe(
		profile: DureBackendProfileSummary,
	): Promise<ObservedBackend> {
		let authority: DureBackendRouteAuthorityV1;
		try {
			authority = await runtime.authority(profile.id);
		} catch (error) {
			observed.delete(profile.id);
			return {
				profile,
				remote: null,
				observation: failedReleaseObservation(error),
			};
		}
		const remote =
			authority.target.source === "ssh" ? authority.target.remote : null;
		const previous = observed.get(profile.id);
		const current =
			previous?.revision === authority.revision ? previous : undefined;
		if (current && current.retryAt > runtime.now()) {
			return { profile, remote, observation: current.observation };
		}
		const observation = await runtime.observe(authority);
		const failures = answered(observation) ? 0 : (current?.failures ?? 0) + 1;
		observed.set(profile.id, {
			revision: authority.revision,
			observation,
			failures,
			retryAt:
				runtime.now() +
				(failures === 0
					? ANSWERED_RECHECK_MS
					: backendFeedRetryDelayMs(failures)),
		});
		return { profile, remote, observation };
	}

	async function check() {
		const profiles = await runtime
			.profiles()
			.catch((): readonly DureBackendProfileSummary[] => []);
		for (const profileId of observed.keys()) {
			if (!profiles.some((profile) => profile.id === profileId))
				observed.delete(profileId);
		}
		return Promise.all(profiles.map(observe));
	}

	function begin(work: () => Promise<readonly ObservedBackend[]>) {
		const begun = work().finally(() => {
			if (pass === begun) pass = undefined;
		});
		pass = begun;
		return begun;
	}

	return (anew = false) => {
		const underWay = pass;
		if (!anew) return underWay ?? begin(check);
		return begin(async () => {
			await underWay;
			observed.clear();
			return check();
		});
	};
}
