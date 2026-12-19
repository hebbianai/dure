// What removing an SSH Host did to the other Hosts of its server (#2498). What
// went with it, a consent or a key, is gone, so nothing else says why the
// others' backends changed. Kept until that is over or the app quits.
import { create } from "zustand";

export const useRemovedHostsStore = create<{
	/** By the profile whose backend's messages stopped: the name of the Host
	 * they were on through. */
	readonly messages: Readonly<Record<string, string>>;
	/** By the address whose key was taken back (`keyAddress`): the name of the
	 * Host it was accepted for. */
	readonly keys: Readonly<Record<string, string>>;
}>(() => ({ messages: {}, keys: {} }));

/** Messages from the backend of each profile stopped when `host` was removed. */
export function noteMessagesStopped(
	profileIds: readonly string[],
	host: string,
) {
	useRemovedHostsStore.setState(({ messages }) => ({
		messages: {
			...messages,
			...Object.fromEntries(profileIds.map((profileId) => [profileId, host])),
		},
	}));
}

/** Messages from the backend of each profile are on again, or the profile is
 * gone. */
export function forgetMessagesStopped(profileIds: readonly string[]) {
	useRemovedHostsStore.setState((state) =>
		profileIds.some((profileId) => profileId in state.messages)
			? { messages: without(state.messages, profileIds) }
			: state,
	);
}

/** What a server's key is trusted for: its address, whoever logs in. */
interface KeyAddress {
	readonly host: string;
	readonly port: number;
}
export const keyAddress = ({ host, port }: KeyAddress) =>
	`${host.toLowerCase()}:${port}`;

/** `host`, whose key was accepted in Dure, was removed, and the key with it. */
export function noteKeyRemoved(host: KeyAddress & { readonly name: string }) {
	useRemovedHostsStore.setState(({ keys }) => ({
		keys: { ...keys, [keyAddress(host)]: host.name },
	}));
}

/** A key was accepted for that address again. */
export function forgetKeyRemoved(address: KeyAddress) {
	useRemovedHostsStore.setState((state) =>
		keyAddress(address) in state.keys
			? { keys: without(state.keys, [keyAddress(address)]) }
			: state,
	);
}

const without = (
	notes: Readonly<Record<string, string>>,
	gone: readonly string[],
) =>
	Object.fromEntries(
		Object.entries(notes).filter(([name]) => !gone.includes(name)),
	);
