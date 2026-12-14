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

/** The app tells every window with this when Dure's known_hosts changes: an
 *  accept, a connection retiring a key, or a key taken back. */
const DURE_ACCEPTED_KEYS_EVENT = "dure://ssh/accepted-keys-changed";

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

/** The keys accepted in Dure, read when the list mounts and again each time
 *  they change, while `reading`. An app that can't read them answers none. */
export function useDureAcceptedKeys(reading = true): DureAcceptedKeysByHost {
	const [keys, setKeys] = useState(NONE);
	useEffect(() => {
		if (!reading) return;
		let mounted = true;
		let latest = 0;
		const read = () => {
			const reading = ++latest;
			// An app that keeps no keys of its own lists none.
			void backendSupports(BACKEND_FEATURES.sshHostAcceptedKeys)
				.then((supported) => (supported ? sshDureAcceptedKeys() : []))
				.then(
				(listed) => {
					if (mounted && reading === latest) setKeys(acceptedKeysByHost(listed));
				},
				(error) => console.error("[ssh accepted keys]", error),
			);
		};
		read();
		const stop = disposableListener(listenWhenReady(DURE_ACCEPTED_KEYS_EVENT, read));
		return () => {
			mounted = false;
			stop();
		};
	}, [reading]);
	return reading ? keys : NONE;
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
