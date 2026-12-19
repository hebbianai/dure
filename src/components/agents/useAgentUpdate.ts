import { useMemo, useRef, useSyncExternalStore } from "react";
import {
	type AgentUpdateCandidate,
	olderLocalAgents,
	restingState,
} from "@/lib/agents/agentUpdate";
import {
	type AgentUpdateRow,
	type AgentUpdateRunState,
	getAgentUpdateRun,
	heldAgentUpdateRow,
	subscribeAgentUpdateRun,
} from "@/lib/agents/agentUpdateRun";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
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

/** What `agentId`'s pane says while the agent moves to a newer Dure:
 * - Update agents restarts it: from the end of its old session until the
 *   restart is answered, in place of saying that it ended. Before the backend
 *   stops it the agent runs as it was, and one the backend refuses never
 *   ends, so neither shows it.
 * - The pane's own "Update to <release>", or Refresh, replaces the Host of an
 *   agent on an older Dure: while that request is out.
 * Null otherwise; the pane's own rehost then says what it does. */
export function useAgentUpdatingLine(
	agentId: string,
	paneId: string,
): string | null {
	const runTo = useSyncExternalStore(
		subscribeAgentUpdateRun,
		() =>
			getAgentUpdateRun().rows.find(
				(row) => row.agentId === agentId && row.state.kind === "updating",
			)?.toVersion ?? null,
	);
	const ended = useStore((state) => state.agentActivity[agentId] === "exited");
	const rehosting = usePaneActionPending(paneId, "rehost");
	const offer = useAgentUpdateOffer(rehosting ? agentId : undefined);
	// The release its request started for: the agent stops counting as older
	// once the new Host is recorded, a moment before the request settles.
	const paneTo = useRef<string | null>(null);
	paneTo.current = rehosting ? (offer?.toVersion ?? paneTo.current) : null;
	const version = runTo !== null && ended ? runTo : paneTo.current;
	return version === null
		? null
		: t("agents.update.paneUpdating", { version });
}

/** What `agentId`'s pane offers to move it to the installed Dure: its
 * update, or, while the Update agents run has it in hand, that row instead,
 * since it was already asked. */
export function usePaneAgentUpdate(agentId: string | undefined): {
	offer?: AgentUpdateCandidate;
	held?: AgentUpdateRow;
} {
	const offer = useAgentUpdateOffer(agentId);
	const held = useSyncExternalStore(subscribeAgentUpdateRun, () =>
		agentId === undefined
			? undefined
			: heldAgentUpdateRow(agentId, getAgentUpdateRun()),
	);
	return held ? { held } : { offer };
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

/** The update `agentId`'s pane offers: while the agent runs an older Dure
 * than the installed one, as Update agents counts it. */
export function useAgentUpdateOffer(
	agentId: string | undefined,
): AgentUpdateCandidate | undefined {
	const version = useInstalledDureVersion();
	const agent = useStore((state) =>
		agentId === undefined
			? undefined
			: state.agents.find((one) => one.id === agentId),
	);
	const projects = useStore((state) => state.projects);
	const sessions = useStore((state) => state.hmuxSessionMetadata);
	return useMemo(
		() =>
			version === null || agent === undefined
				? undefined
				: olderLocalAgents([agent], projects, sessions, version)[0],
		[version, agent, projects, sessions],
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
