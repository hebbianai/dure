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
//
// A backend another generation replaced is pinned again here by itself when
// the CLI finds the install this computer pinned, on the same or a newer
// release: another computer updated it (`dure backend repin --if-updated`,
// #1995). The CLI makes every check and writes nothing when one fails; a
// check that failed stands while the profile pins that generation, so it is
// asked once, and the status names it.

import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import type { SshBackendPresentationTarget } from "@/lib/cli/backendPresentationTarget";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	type BackendActionOutcome,
	repinDureBackend,
} from "@/lib/ipc/dureBackendActions";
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
	/** Why the CLI did not pin a replaced backend again by itself, as its
	 * refusal code; absent while it is still to be asked. */
	readonly followRefusal?: string;
}

export interface BackendReleaseRuntime {
	profiles(): Promise<readonly DureBackendProfileSummary[]>;
	authority(profileId: string): Promise<DureBackendRouteAuthorityV1>;
	observe(
		authority: DureBackendRouteAuthorityV1,
	): Promise<DureBackendReleaseObservation>;
	/** Pins `profileId` to the backend that replaced the one it pinned, only
	 * when it is the same install on the same or a newer release. */
	follow(profileId: string): Promise<BackendActionOutcome>;
	now(): number;
}

const nativeRuntime: BackendReleaseRuntime = {
	profiles: listDureBackendProfiles,
	authority: (profileId) => resolveSelectedDureBackendRouteAuthority(profileId),
	observe: (authority) => observeDureBackendRelease(authority),
	follow: (profileId) => repinDureBackend(profileId, { ifUpdated: true }),
	now: () => Date.now(),
};

interface Observed {
	readonly revision: string;
	readonly observation: DureBackendReleaseObservation;
	readonly failures: number;
	readonly retryAt: number;
	readonly followRefusal?: string;
}

const ANSWERED_RECHECK_MS = 5 * 60_000;

/** Refusals that stand while the profile pins the same generation: another
 * backend or another install runs there, an older release, or this computer
 * recorded nothing of the install it pinned. Any other (the host couldn't be
 * read, another window's action under way) is asked again with the backoff. */
const STANDING_REFUSALS: ReadonlySet<string> = new Set([
	"backend_profiles_repin_other_backend",
	"backend_profiles_repin_other_install",
	"backend_profiles_repin_older_release",
	"backend_profiles_repin_unrecorded",
]);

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

	/** `profile` as the catalog reads now, after it was pinned again. */
	async function reread(
		profile: DureBackendProfileSummary,
	): Promise<DureBackendProfileSummary> {
		const profiles = await runtime
			.profiles()
			.catch((): readonly DureBackendProfileSummary[] => []);
		return profiles.find(({ id }) => id === profile.id) ?? profile;
	}

	/** With `follows`, a replaced backend is pinned again by itself when the
	 * CLI vouches for it; once it was, it is read anew without. */
	async function observe(
		profile: DureBackendProfileSummary,
		follows = true,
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
		const refused = (followRefusal: string | undefined) =>
			followRefusal === undefined ? {} : { followRefusal };
		if (current && current.retryAt > runtime.now()) {
			return {
				profile,
				remote,
				observation: current.observation,
				...refused(current.followRefusal),
			};
		}
		const observation = await runtime.observe(authority);
		let followRefusal =
			observation.state === "replaced" ? current?.followRefusal : undefined;
		// Only an SSH profile is pinned again; this computer's own backend
		// is never another computer's to update.
		if (
			observation.state === "replaced" &&
			followRefusal === undefined &&
			follows &&
			profile.kind === "ssh"
		) {
			const outcome = await runtime.follow(profile.id);
			if (outcome.kind === "done") {
				observed.delete(profile.id);
				return observe(await reread(profile), false);
			}
			if (STANDING_REFUSALS.has(outcome.code)) followRefusal = outcome.code;
		}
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
			...refused(followRefusal),
		});
		return { profile, remote, observation, ...refused(followRefusal) };
	}

	async function check() {
		const profiles = await runtime
			.profiles()
			.catch((): readonly DureBackendProfileSummary[] => []);
		for (const profileId of observed.keys()) {
			if (!profiles.some((profile) => profile.id === profileId))
				observed.delete(profileId);
		}
		return Promise.all(profiles.map((profile) => observe(profile)));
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
