import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import {
	type AgentUpdateCandidate,
	olderLocalAgents,
	restingState,
} from "@/lib/agents/agentUpdate";
import {
	type AgentUpdateRow,
	type AgentUpdateRunState,
	getAgentUpdateRun,
	subscribeAgentUpdateRun,
} from "@/lib/agents/agentUpdateRun";
import { backendCapabilities } from "@/lib/ipc/core";
import { useStore } from "@/store";

export function useAgentUpdateRun(): AgentUpdateRunState {
	return useSyncExternalStore(subscribeAgentUpdateRun, getAgentUpdateRun);
}

/** The Dure release installed on this computer, the one a restart starts;
 * null until known. */
export function useInstalledDureVersion(): string | null {
	const [version, setVersion] = useState<string | null>(null);
	useEffect(() => {
		let disposed = false;
		void backendCapabilities().then((capabilities) => {
			if (!disposed) setVersion(capabilities?.packageVersion ?? null);
		});
		return () => {
			disposed = true;
		};
	}, []);
	return version;
}

/** This computer's terminal agents whose Host runs an older Dure than the
 * installed one, by name; none until that is known. */
export function useOlderAgents(): AgentUpdateCandidate[] {
	const version = useInstalledDureVersion();
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const sessions = useStore((state) => state.hmuxSessionMetadata);
	return useMemo(
		() =>
			version === null
				? []
				: olderLocalAgents(agents, projects, sessions, version),
		[version, agents, projects, sessions],
	);
}

/** Each of `older` as its Host reads now: the list before a run. */
export function useRestingRows(
	older: readonly AgentUpdateCandidate[],
): AgentUpdateRow[] {
	const agents = useStore((state) => state.agents);
	const runtimes = useStore((state) => state.sessionAgentRuntimeState);
	return useMemo(
		() =>
			older.map((candidate) => {
				const sessionId = agents.find(
					(agent) => agent.id === candidate.agentId,
				)?.sessionId;
				return {
					...candidate,
					state: restingState(
						sessionId === undefined ? undefined : runtimes[sessionId],
					),
				};
			}),
		[older, agents, runtimes],
	);
}

/** The version the card was answered "Not now" for, and how to answer it. */
export function useAgentUpdateNotNow(): [
	string | undefined,
	(version: string) => void,
] {
	const notNow = useStore((state) => state.uiPrefs.agentUpdateNotNow);
	const setUiPrefs = useStore((state) => state.setUiPrefs);
	return [notNow, (version) => setUiPrefs({ agentUpdateNotNow: version })];
}
