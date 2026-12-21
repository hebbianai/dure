import { isDureBackendProfileIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { isNewerVersion } from "@/lib/updates/version";

/** What the Update agents card was answered "Not now" for: the newest
 * release it offered on each backend, by backend profile. The card comes
 * back once a backend offers a newer release than the one seen there. */
export type AgentUpdateNotNow = Readonly<Record<string, string>>;

/** What the card offers one agent: its backend and the release it goes to
 * there. A shape of its own, since the settings that keep the answer can't
 * depend on the agents' modules. */
type Offered = { readonly profileId: string; readonly toVersion: string };

/** The profile of the backend on this computer. */
const LOCAL_PROFILE = "local";
/** More backends than anyone configures; a stored answer past it is not
 * one the app wrote. */
const MAX_BACKENDS = 64;
const MAX_RELEASE_LENGTH = 64;

/** The newest release `candidates` offer on each backend. */
export function offeredReleases(
	candidates: readonly Offered[],
): Record<string, string> {
	const offered: Record<string, string> = {};
	for (const { profileId, toVersion } of candidates) {
		const seen = offered[profileId];
		if (seen === undefined || isNewerVersion(toVersion, seen)) {
			offered[profileId] = toVersion;
		}
	}
	return offered;
}

/** Whether one of `candidates` can go to a newer release on its backend
 * than "Not now" saw there. */
export function offersNewerThan(
	candidates: readonly Offered[],
	notNow: AgentUpdateNotNow | undefined,
): boolean {
	return candidates.some(({ profileId, toVersion }) => {
		const seen = notNow?.[profileId];
		return seen === undefined || isNewerVersion(toVersion, seen);
	});
}

/** "Not now" answered for `candidates`: what it saw on their backends, beside
 * what it saw on others before. */
export function answerNotNow(
	notNow: AgentUpdateNotNow | undefined,
	candidates: readonly Offered[],
): AgentUpdateNotNow {
	return { ...notNow, ...offeredReleases(candidates) };
}

/** A stored "Not now", as the app wrote it; undefined for anything else. One
 * version alone, as the app stored it while Update agents covered this
 * computer only, is this computer's backend's. */
export function normalizeAgentUpdateNotNow(
	value: unknown,
): AgentUpdateNotNow | undefined {
	const release = (one: unknown): one is string =>
		typeof one === "string" &&
		one.length > 0 &&
		one.length <= MAX_RELEASE_LENGTH;
	if (release(value)) return { [LOCAL_PROFILE]: value };
	if (typeof value !== "object" || value === null || Array.isArray(value)) {
		return undefined;
	}
	const entries = Object.entries(value);
	if (
		entries.length > MAX_BACKENDS ||
		!entries.every(
			([profileId, seen]) =>
				isDureBackendProfileIdV1(profileId) && release(seen),
		)
	) {
		return undefined;
	}
	return Object.fromEntries(entries) as AgentUpdateNotNow;
}
