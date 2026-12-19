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
import { t } from "@/lib/i18n";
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

/** What `agentId`'s pane says while Update agents restarts it: from the end
 * of its old session until the restart is answered, in place of saying that
 * it ended. Before the backend stops it the agent runs as it was, and one
 * the backend refuses never ends, so neither shows it. */
export function useAgentUpdatingLine(agentId: string): string | null {
	const toVersion = useSyncExternalStore(
		subscribeAgentUpdateRun,
		() =>
			getAgentUpdateRun().rows.find(
				(row) => row.agentId === agentId && row.state.kind === "updating",
			)?.toVersion ?? null,
	);
	const ended = useStore((state) => state.agentActivity[agentId] === "exited");
	return toVersion !== null && ended
		? t("agents.update.paneUpdating", { version: toVersion })
		: null;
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
				const agent = agents.find((one) => one.id === candidate.agentId);
				return {
					...candidate,
					state: restingState(
						agent === undefined ? undefined : runtimes[agent.sessionId],
						agent,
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
