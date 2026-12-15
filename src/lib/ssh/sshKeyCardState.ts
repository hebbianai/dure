import { useSyncExternalStore } from "react";

// What this window knows about the corner key cards beyond the asks Rust
// keeps: which Agent asked about a key, and which Host's card the person
// brought to the front. Both last while the window runs.

/** Askers kept at once; one more takes the oldest's place. */
const MAX_ASKERS = 256;

/** Which Agent asked about a key, by Host, fingerprint and when the card
 *  stood up: the Agent that runs in the Session the CLI named when its check
 *  raised the card. A card asked again later stands up anew, and names
 *  nobody. It is the CLI's word, shown on the card and never taken as an
 *  identity Dure checked. */
const askers = new Map<string, string>();
/** The card the person brought to the front: its Host and key. */
let inFront: SshKeyCardRef | undefined;
const listeners = new Set<() => void>();

/** One card: the Host it asks for and the key it shows. */
export interface SshKeyCardRef {
	readonly hostId: string;
	readonly fingerprint: string;
}

const keyOf = (...parts: string[]) => parts.join("\n");

let changes = 0;

const tell = () => {
	changes += 1;
	for (const listener of listeners) listener();
};

function subscribe(listener: () => void) {
	listeners.add(listener);
	return () => {
		listeners.delete(listener);
	};
}

/** Notes that the Agent `agentId` asked about `fingerprint`, the key the Host
 *  `hostId`'s server showed, on the card that stood up at `since`. A later
 *  asker of the same card takes its place. */
export function noteSshKeyAsker(
	{ hostId, fingerprint, since }: SshKeyCardRef & { since: string },
	agentId: string,
): void {
	const key = keyOf(hostId, fingerprint, since);
	askers.delete(key);
	if (askers.size >= MAX_ASKERS) {
		const oldest = askers.keys().next().value;
		if (oldest !== undefined) askers.delete(oldest);
	}
	askers.set(key, agentId);
	tell();
}

/** The Agent that asked on the card for `fingerprint` that the Host `hostId`
 *  stood up at `since`, while this window has it. */
export function useSshKeyAsker({
	hostId,
	fingerprint,
	since,
}: SshKeyCardRef & { since: string }): string | undefined {
	const key = keyOf(hostId, fingerprint, since);
	return useSyncExternalStore(subscribe, () => askers.get(key));
}

/** The Agent that asked on that card, outside a component. */
export function sshKeyAskerOf({
	hostId,
	fingerprint,
	since,
}: SshKeyCardRef & { since: string }): string | undefined {
	return askers.get(keyOf(hostId, fingerprint, since));
}

/** A number that changes each time an asker is noted, so a component that
 *  reads {@link sshKeyAskerOf} for many cards renders again. */
export function useSshKeyAskersChanged(): number {
	return useSyncExternalStore(subscribe, () => changes);
}

/** Puts the card that asks about `fingerprint` for the Host `hostId` in
 *  front of the others; a later key of that Host waits its turn. */
export function bringSshKeyCardForward({ hostId, fingerprint }: SshKeyCardRef): void {
	inFront = { hostId, fingerprint };
	tell();
}

/** The card the person brought to the front last. */
export function useSshKeyCardInFront(): SshKeyCardRef | undefined {
	return useSyncExternalStore(subscribe, () => inFront);
}

/** Forgets every asker and the card in front, for tests. */
export function forgetSshKeyCardState(): void {
	askers.clear();
	inFront = undefined;
	tell();
}
