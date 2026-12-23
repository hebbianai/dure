// The folders the person trusted, here and on each server (#3460), read when
// Settings shows them and again after one is taken back.
import { useCallback, useEffect, useState } from "react";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import {
	type FolderTrustGrant,
	folderTrustGiven,
	serverFolderTrustGiven,
} from "@/lib/ipc/dureFolderQuestions";
import { type PhoneServer, phoneServers } from "@/lib/settings/serverPhones";
import { useStore } from "@/store";

interface TrustedPlace {
	/** None: this computer. */
	readonly server?: PhoneServer;
	readonly grants: readonly FolderTrustGrant[];
	/** The server didn't answer: it may have some. */
	readonly unread?: true;
}

const HERE = "";

/** Each place whose answers were read, this computer first. */
export function useTrustedFolders(): {
	places: readonly TrustedPlace[];
	readAgain: () => void;
} {
	const hosts = useStore((state) => state.sshHosts);
	const [places, setPlaces] = useState<ReadonlyMap<string, TrustedPlace>>(
		() => new Map([[HERE, { grants: [] }]]),
	);
	const [reads, setReads] = useState(0);
	// biome-ignore lint/correctness/useExhaustiveDependencies: `reads` is when
	useEffect(() => {
		let current = true;
		const tell = (key: string, place: TrustedPlace) => {
			if (current) setPlaces((before) => new Map(before).set(key, place));
		};
		const failed = (error: unknown) => console.error("[folder trust]", error);
		const readHere = async () => {
			if (await backendSupports(BACKEND_FEATURES.folderTrustAnswers))
				tell(HERE, { grants: await folderTrustGiven() });
		};
		const readServer = async (server: PhoneServer) => {
			try {
				// An older server takes no answers, so it has none.
				const grants = (await serverFolderTrustGiven(server.profileId)) ?? [];
				tell(server.profileId, { server, grants });
			} catch (error) {
				failed(error);
				tell(server.profileId, { server, grants: [], unread: true });
			}
		};
		const readServers = async () => {
			if (!(await backendSupports(BACKEND_FEATURES.serverFolderTrustAnswers))) return;
			const servers = phoneServers(await listDureBackendProfilesIfAny(), hosts);
			const listed = new Set([HERE, ...servers.map(({ profileId }) => profileId)]);
			if (current)
				setPlaces((before) => new Map([...before].filter(([key]) => listed.has(key))));
			await Promise.all(servers.map(readServer));
		};
		readHere().catch(failed);
		readServers().catch(failed);
		return () => {
			current = false;
		};
	}, [reads, hosts]);
	return {
		places: [...places.values()],
		readAgain: useCallback(() => setReads((count) => count + 1), []),
	};
}
