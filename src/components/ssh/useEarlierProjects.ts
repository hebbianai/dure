import { useCallback, useEffect, useRef, useState } from "react";
import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import { useAskingServers } from "@/lib/agents/folderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type EarlierProjects,
	readEarlierProjects,
	recordEarlierProjects,
	settleEarlierProjects,
} from "@/lib/spaces/earlierProjects";
import { useStore } from "@/store";

/** The questions about projects from before, one for each server, while
 *  `asking`: the main window asks. Each server is read as it connects. One out
 *  of reach takes no answer, so its question leaves until it is back. */
export function useEarlierProjects(asking: boolean) {
	const [waiting, setWaiting] = useState<readonly EarlierProjects[]>([]);
	// Which read of a server counts: the last one begun while it is connected.
	const reads = useRef(new Map<string, symbol>());
	const read = useCallback(async (server: string, failures = 0): Promise<void> => {
		// An answer can fail because the server just went.
		if (!useAskingServers.getState().servers.has(server)) return;
		const mine = Symbol(server);
		reads.current.set(server, mine);
		const counts = () => reads.current.get(server) === mine;
		try {
			const found = await readEarlierProjects(
				server,
				useStore.getState(),
				useBackendCompatibilityStore.getState().profiles,
			);
			if (!counts()) return;
			setWaiting((before) => [
				...before.filter((it) => it.server !== server),
				...(found ? [found] : []),
			]);
		} catch (error) {
			// An older server can't say. It is asked again once it is updated.
			if (asRecord(error)?.code === "backend_transport_capability_missing") return;
			console.error("[earlier projects]", server, error);
			setTimeout(() => {
				if (counts()) void read(server, failures + 1);
			}, backendFeedRetryDelayMs(failures));
		}
	}, []);
	useEffect(() => {
		if (!asking || !useStore.persist.hasHydrated()) return;
		recordEarlierProjects(useStore.getState().projects);
		const following = reads.current;
		const follow = (servers: ReadonlySet<string>) => {
			for (const server of [...following.keys()]) if (!servers.has(server)) following.delete(server);
			setWaiting((before) =>
				before.every(({ server }) => servers.has(server))
					? before
					: before.filter(({ server }) => servers.has(server)),
			);
			for (const server of servers) if (!following.has(server)) void read(server);
		};
		follow(useAskingServers.getState().servers);
		const stop = useAskingServers.subscribe(({ servers }) => follow(servers));
		return () => {
			stop();
			following.clear();
			setWaiting([]);
		};
	}, [asking, read]);
	const answered = useCallback(({ server, projects }: EarlierProjects) => {
		settleEarlierProjects(projects.flatMap(({ ids }) => ids));
		setWaiting((before) => before.filter((it) => it.server !== server));
	}, []);
	return { waiting, answered, read };
}
