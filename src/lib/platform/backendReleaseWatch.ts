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
// A backend another generation replaced is pinned again by itself when the
// CLI finds the install this computer pinned, on the same or a newer release:
// another computer updated it (`dure backend repin --if-updated`, #1995). The
// CLI makes every check and writes nothing when one fails. The pass never
// waits for it: the pin runs beside the passes, one at a time per backend,
// and a pass reads the backend as it stands once it ends. A refusal that
// can't change while the profile pins that generation stands for an hour, and
// the status names its check; any other is asked again with the backoff.
//
// The same command settles whether a backend is gone (#2245): when the server
// answered and its login shell found no Dure gateway, the CLI looks whether
// Dure is still installed there. Only its answer that it isn't says so;
// until then, and after any other, the backend can't be reached.

import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import type { SshBackendPresentationTarget } from "@/lib/cli/backendPresentationTarget";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	type BackendActionOutcome,
	repinDureBackendIfUpdated,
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

/** A check `dure backend repin --if-updated` made that failed, so a replaced
 * backend was not pinned again by itself: another install of Dure runs
 * there, or an older release than this computer pinned, with both when the
 * CLI named them. */
export type BackendFailedCheck =
	| { readonly check: "otherInstall" }
	| {
			readonly check: "olderRelease";
			readonly releases?: {
				readonly running: string;
				readonly pinned: string;
			};
	  };

export interface ObservedBackend {
	readonly profile: DureBackendProfileSummary;
	/** Where the profile reaches its backend; null when its route could not be
	 * read. */
	readonly remote: SshBackendPresentationTarget["remote"] | null;
	readonly observation: DureBackendReleaseObservation;
	/** Why a replaced backend was not pinned again by itself, when the row
	 * names it. */
	readonly failedCheck?: BackendFailedCheck;
	/** The server answered, and the CLI found no Dure installed there any
	 * more. */
	readonly gone?: true;
}

export interface BackendReleaseRuntime {
	profiles(): Promise<readonly DureBackendProfileSummary[]>;
	authority(profileId: string): Promise<DureBackendRouteAuthorityV1>;
	observe(
		authority: DureBackendRouteAuthorityV1,
	): Promise<DureBackendReleaseObservation>;
	/** Pins `profileId` to the backend that replaced the one it pinned, only
	 * when it is the same install on the same or a newer release. Its refusal
	 * says when there is none there any more. */
	follow(profileId: string): Promise<BackendActionOutcome>;
	now(): number;
}

const nativeRuntime: BackendReleaseRuntime = {
	profiles: listDureBackendProfiles,
	authority: (profileId) => resolveSelectedDureBackendRouteAuthority(profileId),
	observe: (authority) => observeDureBackendRelease(authority),
	follow: (profileId) => repinDureBackendIfUpdated(profileId),
	now: () => Date.now(),
};

interface Observed {
	readonly revision: string;
	readonly observation: DureBackendReleaseObservation;
	readonly failures: number;
	readonly retryAt: number;
}

/** What an observation has the CLI look into: a backend another generation
 * replaced, or a server that answered without a Dure gateway to run. */
type Followed = "replaced" | "gatewayNotFound";

const followedFor = (
	observation: DureBackendReleaseObservation,
): Followed | undefined =>
	observation.state === "replaced"
		? "replaced"
		: observation.state === "unreachable" && observation.gatewayNotFound
			? "gatewayNotFound"
			: undefined;

/** A refusal that stands for the generation `revision` covers, until
 * `until`, and only for what was looked into: one about a backend that is
 * gone says nothing of one set up there since. */
interface Standing {
	readonly revision: string;
	readonly about: Followed;
	readonly until: number;
	readonly failedCheck?: BackendFailedCheck;
	readonly gone?: true;
}

const ANSWERED_RECHECK_MS = 5 * 60_000;
/** This computer's own backend answers over a local socket; kept strictly below
 * BACKEND_WATCH_INTERVAL_MS (60s) so the 60s watch tick does not skip odd
 * minutes due to IPC latency. */
const LOCAL_ANSWERED_RECHECK_MS = 45_000;
/** One that waits for an older backend to end, or has a failing background
 * loop, is asked again sooner on the next watch or visibility pass. */
const WAITING_RECHECK_MS = 30_000;

/** How long a refusal that stands is kept: the backend there may change
 * again under the same pin, updated after a downgrade, say. */
const STANDING_REFUSAL_MS = 60 * 60_000;

/** The CLI's refusals that can't change while the profile pins the same
 * generation, with the check each names on the row: none for another backend
 * (Pin again's own dead end) or no record (a profile pinned before pins
 * recorded what they reached, which stays as it was); `gone` when no backend
 * is there any more. Any other refusal (the
 * host couldn't be read, another action under way) is asked again with the
 * backoff. */
const STANDING_REFUSALS: ReadonlyMap<
	string,
	BackendFailedCheck["check"] | "gone" | null
> = new Map<string, BackendFailedCheck["check"] | "gone" | null>([
	["backend_profiles_repin_other_backend", null],
	["backend_profiles_repin_other_install", "otherInstall"],
	["backend_profiles_repin_older_release", "olderRelease"],
	["backend_profiles_repin_unrecorded", null],
	["backend_profiles_repin_gone", "gone"],
]);

/** The check a refusal names, with the releases an older release came with. */
function failedCheckOf(
	check: BackendFailedCheck["check"],
	outcome: Extract<BackendActionOutcome, { kind: "refused" }>,
): BackendFailedCheck {
	return check === "olderRelease" && outcome.releases
		? { check, releases: outcome.releases }
		: { check };
}

/** Whether the backend answered, with or without its release. */
const answered = ({ state }: DureBackendReleaseObservation) =>
	state === "reported" || state === "unreported";

/** Every configured backend, in catalog order, with what it answered. With
 * `anew`, each is asked whatever it answered before. */
export type BackendReleaseCheck = (
	anew?: boolean,
) => Promise<readonly ObservedBackend[]>;

/** Returns the check. Overlapping calls share one pass; one that asks anew
 * makes its own after the pass under way, which may hold the old answer.
 * `followed` hears each time a backend was pinned again by itself or
 * refused, after the pass under way, so a pass reads it as it stands. */
export function createBackendReleaseTracker(
	runtime: BackendReleaseRuntime = nativeRuntime,
	followed: () => void = () => {},
): BackendReleaseCheck {
	const observed = new Map<string, Observed>();
	const standing = new Map<string, Standing>();
	const following = new Set<string>();
	let pass: Promise<readonly ObservedBackend[]> | undefined;

	/** The CLI's last refusal about `about` for `profileId` pinning
	 * `revision`, if any. */
	function lastRefusal(profileId: string, revision: string, about: Followed) {
		const refusal = standing.get(profileId);
		return refusal?.revision === revision && refusal.about === about
			? refusal
			: undefined;
	}

	/** That refusal while it stands. */
	function standingFor(profileId: string, revision: string, about: Followed) {
		const refusal = lastRefusal(profileId, revision, about);
		return refusal && refusal.until > runtime.now() ? refusal : undefined;
	}

	/** Pins `profileId` again by itself, beside the passes, unless it is
	 * already being pinned or a refusal about `about` stands for `revision`. */
	function follow(profileId: string, revision: string, about: Followed) {
		if (following.has(profileId) || standingFor(profileId, revision, about))
			return;
		following.add(profileId);
		void runtime.follow(profileId).then((outcome) => {
			following.delete(profileId);
			const check =
				outcome.kind === "refused"
					? STANDING_REFUSALS.get(outcome.code)
					: undefined;
			if (outcome.kind !== "refused" || check === undefined)
				standing.delete(profileId);
			else
				standing.set(profileId, {
					revision,
					about,
					until: runtime.now() + STANDING_REFUSAL_MS,
					...(check === "gone"
						? { gone: true }
						: check && { failedCheck: failedCheckOf(check, outcome) }),
				});
			// A pin changes the profile's route revision, so the next pass
			// reads it anew; a refusal changes what its status says.
			void (pass ?? Promise.resolve()).finally(followed);
		});
	}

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
		const answer = (observation: DureBackendReleaseObservation) => {
			const { id } = profile;
			const { revision } = authority;
			const about = followedFor(observation);
			const failedCheck =
				about === "replaced"
					? standingFor(id, revision, about)?.failedCheck
					: undefined;
			// Said until the CLI answers again, also while it is asked anew.
			const gone =
				about === "gatewayNotFound" && lastRefusal(id, revision, about)?.gone;
			return {
				profile,
				remote,
				observation,
				...(failedCheck && { failedCheck }),
				...(gone && { gone }),
			};
		};
		if (current && current.retryAt > runtime.now()) {
			return answer(current.observation);
		}
		const observation = await runtime.observe(authority);
		// Only an SSH profile is pinned again; this computer's own backend is
		// never another computer's to update.
		const about = followedFor(observation);
		// Whatever else the server says since, its backend isn't known to be
		// gone: the CLI looks again should it say so once more.
		if (
			standing.get(profile.id)?.about === "gatewayNotFound" &&
			about !== "gatewayNotFound"
		)
			standing.delete(profile.id);
		if (about && profile.kind === "ssh")
			follow(profile.id, authority.revision, about);
		const failures = answered(observation) ? 0 : (current?.failures ?? 0) + 1;
		observed.set(profile.id, {
			revision: authority.revision,
			observation,
			failures,
			retryAt:
				runtime.now() +
				(failures > 0
					? backendFeedRetryDelayMs(failures)
					: observation.state === "reported" &&
							(observation.waitsForPrevious ||
								(observation.failingLoops?.length ?? 0) > 0)
						? WAITING_RECHECK_MS
						: profile.kind === "local"
							? LOCAL_ANSWERED_RECHECK_MS
							: ANSWERED_RECHECK_MS),
		});
		return answer(observation);
	}

	async function check() {
		const profiles = await runtime
			.profiles()
			.catch((): readonly DureBackendProfileSummary[] => []);
		for (const known of [observed, standing]) {
			for (const profileId of known.keys()) {
				if (!profiles.some((profile) => profile.id === profileId))
					known.delete(profileId);
			}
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
			// Whether a backend is gone is asked anew too.
			for (const [profileId, refusal] of standing)
				if (refusal.gone) standing.set(profileId, { ...refusal, until: 0 });
			return check();
		});
	};
}
