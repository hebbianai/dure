// Why messages from a backend are off (#2498): they were on through another of
// its Hosts, which was removed. Their consent went with that Host, so nothing
// else says it. Kept until they are on again or the app quits.
import { create } from "zustand";

/** By the profile whose backend they came from: the name of the Host they
 * stopped with. */
export const useStoppedMessagesStore = create<{
	readonly hosts: Readonly<Record<string, string>>;
}>(() => ({ hosts: {} }));

/** Messages from the backend of each profile stopped when `host` was removed. */
export function noteMessagesStopped(
	profileIds: readonly string[],
	host: string,
) {
	useStoppedMessagesStore.setState((state) => ({
		hosts: {
			...state.hosts,
			...Object.fromEntries(profileIds.map((profileId) => [profileId, host])),
		},
	}));
}

/** Messages from the backend of each profile are on again, or the profile is
 * gone. */
export function forgetMessagesStopped(profileIds: readonly string[]) {
	useStoppedMessagesStore.setState((state) =>
		profileIds.some((profileId) => profileId in state.hosts)
			? {
					hosts: Object.fromEntries(
						Object.entries(state.hosts).filter(
							([profileId]) => !profileIds.includes(profileId),
						),
					),
				}
			: state,
	);
}
