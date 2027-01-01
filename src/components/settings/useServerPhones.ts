import { useCallback, useEffect, useRef, useState } from "react";
import type { PairedDevice } from "@/lib/ipc";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { hubHostPhoneRemove, hubHostPhones } from "@/lib/ipc/hostPhones";
import {
	type PhoneServer,
	phoneServers,
	type ServerPhonesRead,
	type UnconfirmedRemoval,
} from "@/lib/settings/serverPhones";
import { durableAppStorage, useStore } from "@/store";

/** Read at draw time. The initial empty list is also what a failed read leaves. */
export function knownToHaveNoSshServers() {
	return (
		useStore.persist.hasHydrated() &&
		durableAppStorage.hydrationReadable() &&
		useStore.getState().sshHosts.length === 0
	);
}

/** The phones each server had when it last answered, while the app runs, by
 *  backend profile: a server that can't be reached still shows them. */
const lastKnown = new Map<string, readonly PairedDevice[]>();
/** Read only what Settings already learned, without opening a connection. */
export const knownServerPhones = (profileId: string) => lastKnown.get(profileId);
const knownOf = (profileId: string) => knownServerPhones(profileId) ?? [];

type ByServer<T> = Readonly<Record<string, T>>;
function without<T>(all: ByServer<T>, profileId: string): ByServer<T> {
	const { [profileId]: _gone, ...others } = all;
	return others;
}

export interface ServerPhonesRow {
	readonly server: PhoneServer;
	readonly read: ServerPhonesRead;
	/** The phone that is being removed from it. */
	readonly removing: string | undefined;
	readonly unconfirmed: UnconfirmedRemoval | undefined;
}

/** The servers and what each said of its phones, once `shown`. Each is asked on
 *  its own, so one that can't be reached holds up no other. Whoever reads a
 *  server's phones does it here, so the list knows what a pairing step saw. */
export function useServerPhones(shown: boolean) {
	const hosts = useStore((state) => state.sshHosts);
	const [servers, setServers] = useState<readonly PhoneServer[]>([]);
	const [loaded, setLoaded] = useState(false);
	const [reads, setReads] = useState<ByServer<ServerPhonesRead>>({});
	const [removing, setRemoving] = useState<ByServer<string>>({});
	/** Stays until a list shows that the phone is gone, or the person tries
	 *  again: until then the phone may have access. */
	const [unconfirmed, setUnconfirmed] = useState<ByServer<UnconfirmedRemoval>>({});
	/** The latest question to each server: an older one's answer is not shown. */
	const asked = useRef(new Map<string, number>());
	const alive = useRef(true);

	useEffect(() => {
		alive.current = true;
		return () => {
			alive.current = false;
		};
	}, []);

	/** Ask a server for its phones, and fail if it can't say. */
	const devices = useCallback(async (profileId: string): Promise<PairedDevice[]> => {
		const question = (asked.current.get(profileId) ?? 0) + 1;
		asked.current.set(profileId, question);
		const isLatest = () => alive.current && asked.current.get(profileId) === question;
		const show = (read: ServerPhonesRead) => {
			if (isLatest()) setReads((all) => ({ ...all, [profileId]: read }));
		};
		try {
			const phones = await hubHostPhones(profileId);
			const listed = phones.state === "on" ? phones.devices : [];
			lastKnown.set(profileId, listed);
			show({ kind: "read", phones });
			if (isLatest())
				setUnconfirmed((all) =>
					all[profileId] &&
					!listed.some(({ device_id }) => device_id === all[profileId].device.device_id)
						? without(all, profileId)
						: all,
				);
			return listed;
		} catch (cause) {
			show({ kind: "failed", cause, known: knownOf(profileId) });
			throw cause;
		}
	}, []);

	/** Ask a server again, for the list alone. */
	const read = useCallback(
		(profileId: string) => devices(profileId).then(() => {}, () => {}),
		[devices],
	);

	/** What the list says of a server may no longer be so. */
	const expectChange = useCallback((profileId: string) => {
		setReads((all) => ({
			...all,
			[profileId]: { kind: "reading", known: knownOf(profileId) },
		}));
	}, []);

	useEffect(() => {
		if (!shown) return;
		let current = true;
		setLoaded(false);
		void listDureBackendProfilesIfAny().then(
			(profiles) => {
				if (current) { setServers(phoneServers(profiles, hosts)); setLoaded(true); }
			},
			// Settings → Backends says why they can't be read.
			() => {},
		);
		return () => {
			current = false;
		};
	}, [shown, hosts]);

	useEffect(() => {
		for (const { profileId } of servers)
			if (!asked.current.has(profileId)) void read(profileId);
	}, [servers, read]);

	const retry = useCallback(
		(profileId: string) => {
			expectChange(profileId);
			void read(profileId);
		},
		[expectChange, read],
	);

	const remove = useCallback(
		async (profileId: string, device: PairedDevice) => {
			const isOther = ({ device_id }: PairedDevice) => device_id !== device.device_id;
			setRemoving((all) => ({ ...all, [profileId]: device.device_id }));
			setUnconfirmed((all) => without(all, profileId));
			try {
				await hubHostPhoneRemove(profileId, device.device_id);
				lastKnown.set(profileId, knownOf(profileId).filter(isOther));
			} catch (cause) {
				// The answer may be lost after the server did it: the list read next
				// decides.
				if (alive.current)
					setUnconfirmed((all) => ({ ...all, [profileId]: { device, cause } }));
			}
			await read(profileId);
			if (alive.current) setRemoving((all) => without(all, profileId));
		},
		[read],
	);

	const rows: ServerPhonesRow[] = servers.map((server) => ({
		server,
		read: reads[server.profileId] ?? { kind: "reading", known: knownOf(server.profileId) },
		removing: removing[server.profileId],
		unconfirmed: unconfirmed[server.profileId],
	}));
	return { sshHosts: hosts, rows, loaded, devices, read, expectChange, retry, remove };
}
