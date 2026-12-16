import { useEffect, useState } from "react";
import {
	BACKEND_FEATURES,
	backendSupports,
	type SshAcceptedKey,
	sshDureAcceptedKeys,
} from "@/lib/ipc";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { formatMoment } from "@/lib/ui/moment";

/** The app tells every window with this when Dure's known_hosts changes (an
 *  accept, a connection retiring a key, or a key taken back) and when a key
 *  starts or stops waiting for the person. */
const SSH_KEY_TRUST_EVENT = "dure://ssh/key-trust-changed";

/** Calls `listener` each time Dure's SSH key trust changes, as the app
 *  tells every window; resolves to what stops it. */
export function onSshKeyTrustChanged(listener: () => void): Promise<() => void> {
	return listenWhenReady(SSH_KEY_TRUST_EVENT, listener);
}

/** The keys accepted in Dure, by the Host each was accepted for. */
export type DureAcceptedKeysByHost = ReadonlyMap<string, readonly SshAcceptedKey[]>;

const NONE: DureAcceptedKeysByHost = new Map();

export function acceptedKeysByHost(
	keys: readonly SshAcceptedKey[],
): DureAcceptedKeysByHost {
	const byHost = new Map<string, SshAcceptedKey[]>();
	for (const key of keys) {
		const listed = byHost.get(key.hostId);
		if (listed) listed.push(key);
		else byHost.set(key.hostId, [key]);
	}
	return byHost;
}

/** What `list` answers, read when the caller mounts and again each time
 *  Dure's SSH key trust changes, while `reading`, as `shape` makes it. An app
 *  without `feature` lists nothing; `empty` stands for nothing. */
export function useSshKeyTrustList<Item, Shaped>(
	feature: string,
	list: () => Promise<Item[]>,
	shape: (items: readonly Item[]) => Shaped,
	empty: Shaped,
	reading: boolean,
): Shaped {
	const [listed, setListed] = useState(empty);
	useEffect(() => {
		if (!reading) return;
		let mounted = true;
		let latest = 0;
		const read = () => {
			const reading = ++latest;
			void backendSupports(feature)
				.then((supported) => (supported ? list() : []))
				.then(
					(items) => {
						if (mounted && reading === latest) setListed(shape(items));
					},
					(error) => console.error("[ssh key trust]", feature, error),
				);
		};
		read();
		const stop = disposableListener(onSshKeyTrustChanged(read));
		return () => {
			mounted = false;
			stop();
		};
	}, [feature, list, shape, reading]);
	return reading ? listed : empty;
}

/** The keys accepted in Dure, read when the list mounts and again each time
 *  they change, while `reading`. An app that can't read them answers none. */
export function useDureAcceptedKeys(reading = true): DureAcceptedKeysByHost {
	return useSshKeyTrustList(
		BACKEND_FEATURES.sshHostAcceptedKeys,
		sshDureAcceptedKeys,
		acceptedKeysByHost,
		NONE,
		reading,
	);
}

/** The locale key naming how a key was accepted. */
export function acceptedViaKey(via: string): string {
	return via === "fingerprint"
		? "ssh.acceptedKey.viaCli"
		: "ssh.acceptedKey.viaDure";
}

/** The day a key was accepted, in the reader's language; null for a time
 *  that doesn't read. */
export function acceptedOn(at: string): string | null {
	const ms = Date.parse(at);
	return Number.isFinite(ms)
		? formatMoment("acceptedOn", { year: "numeric", month: "short", day: "numeric" }, ms)
		: null;
}
