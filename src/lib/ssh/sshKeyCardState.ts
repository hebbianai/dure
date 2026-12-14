import { useSyncExternalStore } from "react";

// What this window knows about the corner key cards beyond the asks Rust
// keeps: which Agent asked about a key, and which Host's card the person
// brought to the front. Both last while the window runs.

/** Askers kept at once; one more takes the oldest's place. */
const MAX_ASKERS = 256;

/** Which Agent asked about a key, by Host and fingerprint: the Agent that
 *  runs in the Session the CLI named when its check raised the card. It is
 *  the CLI's word, shown on the card and never taken as an identity Dure
 *  checked. */
const askers = new Map<string, string>();
let inFront: string | undefined;
const listeners = new Set<() => void>();

const keyOf = (hostId: string, fingerprint: string) =>
	`${hostId}\n${fingerprint}`;

const tell = () => {
	for (const listener of listeners) listener();
};

function subscribe(listener: () => void) {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

/** Notes that the Agent `agentId` asked about `fingerprint`, the key the Host
 *  `hostId`'s server showed. A later asker of the same key takes its place. */
export function noteSshKeyAsker(
	hostId: string,
	fingerprint: string,
	agentId: string,
): void {
	const key = keyOf(hostId, fingerprint);
	askers.delete(key);
	if (askers.size >= MAX_ASKERS) {
		const oldest = askers.keys().next().value;
		if (oldest !== undefined) askers.delete(oldest);
	}
	askers.set(key, agentId);
	tell();
}

/** The Agent that asked about `fingerprint` for the Host `hostId`, while this
 *  window has it. */
export function useSshKeyAsker(
	hostId: string,
	fingerprint: string,
): string | undefined {
	const key = keyOf(hostId, fingerprint);
	return useSyncExternalStore(subscribe, () => askers.get(key));
}

/** Puts the Host `hostId`'s waiting card in front of the others. */
export function bringSshKeyCardForward(hostId: string): void {
	inFront = hostId;
	tell();
}

/** The Host whose card the person brought to the front last. */
export function useSshKeyCardInFront(): string | undefined {
	return useSyncExternalStore(subscribe, () => inFront);
}

/** Forgets every asker and the card in front, for tests. */
export function forgetSshKeyCardState(): void {
	askers.clear();
	inFront = undefined;
	tell();
}
