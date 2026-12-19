import { useMemo, useSyncExternalStore } from "react";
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
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";

export function useAgentUpdateRun(): AgentUpdateRunState {
	return useSyncExternalStore(subscribeAgentUpdateRun, getAgentUpdateRun);
}

/** The Dure release a restart starts on this computer: its backend's, while
 * that backend is current with this app. Null otherwise, as while it is
 * still read, older than the app, or waiting for the one it replaced: a
 * restart then would not reach the installed release. */
export function useInstalledDureVersion(): string | null {
	return useBackendCompatibilityStore((state) =>
		state.localBackend?.kind === "current" ? state.localBackend.version : null,
	);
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
function useRestingRows(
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

/** The list: the run's agents as they ended or stand, then the agents that
 * run an older Dure and aren't in it, as their Hosts read. */
export function useAgentUpdateRows(
	run: AgentUpdateRunState,
	older: readonly AgentUpdateCandidate[],
): AgentUpdateRow[] {
	const resting = useRestingRows(older);
	return useMemo(() => {
		const listed = new Set(run.rows.map((row) => row.agentId));
		return [...run.rows, ...resting.filter((row) => !listed.has(row.agentId))];
	}, [run.rows, resting]);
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
