import { useCallback, useEffect, useRef, useState } from "react";
import { useAskingServers } from "@/lib/agents/folderQuestions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type EarlierProjects,
	noteEarlierProjectsAnswered,
	readEarlierProjects,
} from "@/lib/spaces/earlierProjects";
import { useStore } from "@/store";

/** The questions about projects added before, one for each server, while
 *  `asking`: the main window asks. Each server is read as it connects, with the
 *  projects the app has then, so none that is being added now is among them. A
 *  server out of reach takes no answer, so its question leaves until it is back. */
export function useEarlierProjects(asking: boolean) {
	const [waiting, setWaiting] = useState<readonly EarlierProjects[]>([]);
	// Which read of a server counts: the last one begun while it is connected.
	const reads = useRef(new Map<string, symbol>());
	const read = useCallback(async (server: string) => {
		const mine = Symbol(server);
		reads.current.set(server, mine);
		const found = await readEarlierProjects(
			server,
			useStore.getState(),
			useBackendCompatibilityStore.getState().profiles,
		);
		if (reads.current.get(server) !== mine) return;
		setWaiting((before) => [
			...before.filter((it) => it.server !== server),
			...(found ? [found] : []),
		]);
	}, []);
	useEffect(() => {
		if (!asking) return;
		const following = reads.current;
		const follow = (servers: ReadonlySet<string>) => {
			for (const server of [...following.keys()]) if (!servers.has(server)) following.delete(server);
			setWaiting((before) =>
				before.every(({ server }) => servers.has(server))
					? before
					: before.filter(({ server }) => servers.has(server)),
			);
			for (const server of servers)
				if (!following.has(server))
					// Asked again when it next connects.
					read(server).catch((error) => console.error("[earlier projects]", server, error));
		};
		follow(useAskingServers.getState().servers);
		const stop = useAskingServers.subscribe(({ servers }) => follow(servers));
		return () => {
			stop();
			following.clear();
			setWaiting([]);
		};
	}, [asking, read]);
	const answered = useCallback((server: string) => {
		noteEarlierProjectsAnswered(server);
		setWaiting((before) => before.filter((it) => it.server !== server));
	}, []);
	return { waiting, answered, read };
}
