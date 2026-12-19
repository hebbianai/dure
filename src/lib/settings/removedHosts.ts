// What removing an SSH Host did to the other Hosts of its server (#2498). What
// went with it, a consent or a key, is gone, so nothing else says why the
// others' backends changed. Kept until that is over or the app quits.
import { create } from "zustand";

export const useRemovedHostsStore = create<{
	/** By the profile whose backend's messages stopped: the name of the Host
	 * they were on through. */
	readonly messages: Readonly<Record<string, string>>;
	/** By the profile that pins no host key any more: the name of the Host its
	 * key was accepted for. */
	readonly keys: Readonly<Record<string, string>>;
}>(() => ({ messages: {}, keys: {} }));

type Notes = "messages" | "keys";

const note = (what: Notes, profileIds: readonly string[], host: string) =>
	useRemovedHostsStore.setState((state) => ({
		[what]: {
			...state[what],
			...Object.fromEntries(profileIds.map((profileId) => [profileId, host])),
		},
	}));

const forget = (what: Notes, profileIds: readonly string[]) =>
	useRemovedHostsStore.setState((state) =>
		profileIds.some((profileId) => profileId in state[what])
			? {
					[what]: Object.fromEntries(
						Object.entries(state[what]).filter(
							([profileId]) => !profileIds.includes(profileId),
						),
					),
				}
			: state,
	);

/** Messages from the backend of each profile stopped when `host` was removed. */
export const noteMessagesStopped = (
	profileIds: readonly string[],
	host: string,
) => note("messages", profileIds, host);

/** Messages from the backend of each profile are on again, or the profile is
 * gone. */
export const forgetMessagesStopped = (profileIds: readonly string[]) =>
	forget("messages", profileIds);

/** Each profile lost its only host key when `host` was removed. */
export const noteKeyLost = (profileIds: readonly string[], host: string) =>
	note("keys", profileIds, host);

/** Each profile pins a host key again, or is gone. */
export const forgetKeyLost = (profileIds: readonly string[]) =>
	forget("keys", profileIds);
