// The folders the person trusted, here and on each server (#3460), read when
// Settings shows them and again after one is taken back.
import { useCallback, useEffect, useMemo, useState } from "react";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import {
	type FolderTrustGrant,
	folderTrustGiven,
	serverFolderTrustGiven,
} from "@/lib/ipc/dureFolderQuestions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { backendsByAttention } from "@/lib/platform/backendStatus";
import { type PhoneServer, phoneServers } from "@/lib/settings/serverPhones";
import { useStore } from "@/store";

interface Read {
	readonly grants: readonly FolderTrustGrant[];
	/** The server didn't answer: it may have some. */
	readonly unread?: true;
}

interface TrustedPlace extends Read {
	/** None: this computer. */
	readonly server?: PhoneServer;
}

const NONE: Read = { grants: [] };

/** This computer, then each server in the order of Settings → Servers. */
export function useTrustedFolders(): {
	places: readonly TrustedPlace[];
	readAgain: () => void;
} {
	const hosts = useStore((state) => state.sshHosts);
	const backends = useBackendCompatibilityStore((state) => state.backends);
	const [here, setHere] = useState(NONE);
	const [servers, setServers] = useState<readonly PhoneServer[]>([]);
	const [there, setThere] = useState<ReadonlyMap<string, Read>>(new Map());
	const [reads, setReads] = useState(0);
	// `reads` is when to read again.
	useEffect(() => {
		let current = true;
		const failed = (error: unknown) => console.error("[folder trust]", error);
		const readHere = async () => {
			if (!(await backendSupports(BACKEND_FEATURES.folderTrustAnswers))) return;
			const grants = await folderTrustGiven();
			if (current) setHere({ grants });
		};
		const readServer = async ({ profileId }: PhoneServer) => {
			const read = await serverFolderTrustGiven(profileId).then(
				// An older server takes no answers, so it has none.
				(grants): Read => ({ grants: grants ?? [] }),
				(error): Read => {
					failed(error);
					return { grants: [], unread: true };
				},
			);
			if (current) setThere((before) => new Map(before).set(profileId, read));
		};
		const readServers = async () => {
			if (!(await backendSupports(BACKEND_FEATURES.serverFolderTrustAnswers))) return;
			const listed = phoneServers(await listDureBackendProfilesIfAny(), hosts);
			if (current) setServers(listed);
			await Promise.all(listed.map(readServer));
		};
		readHere().catch(failed);
		readServers().catch(failed);
		return () => {
			current = false;
		};
	}, [reads, hosts]);
	const places = useMemo(() => {
		const order = backendsByAttention(backends).map(({ profileId }) => profileId);
		// One not read there yet comes last.
		const rank = ({ profileId }: PhoneServer) => {
			const at = order.indexOf(profileId);
			return at < 0 ? order.length : at;
		};
		return [
			here,
			...[...servers]
				.sort((left, right) => rank(left) - rank(right))
				.map((server) => ({ server, ...(there.get(server.profileId) ?? NONE) })),
		];
	}, [here, servers, there, backends]);
	return { places, readAgain: useCallback(() => setReads((count) => count + 1), []) };
}
