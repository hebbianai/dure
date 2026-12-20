import {
	useEffect,
	useMemo,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import { useShallow } from "zustand/react/shallow";
import {
	type AgentUpdateCandidate,
	agentSessionSummary,
	olderLocalAgent,
	olderLocalAgents,
	restingState,
} from "@/lib/agents/agentUpdate";
import { automaticAgentUpdateSupported } from "@/lib/agents/agentUpdateAutomatic";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import {
	type AgentUpdateRow,
	type AgentUpdateRunState,
	agentUpdateRowInHand,
	getAgentUpdateRun,
	startAutomaticAgentUpdate,
	subscribeAgentUpdateRun,
} from "@/lib/agents/agentUpdateRun";
import { listDureBackendProfiles } from "@/lib/ipc/dureBackendProfiles";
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
 * - Its pane's Refresh replaces the Host of an agent on an older Dure: while
 *   that request is out.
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
 * since it is the run's to ask. `refused` is its row when the run could not
 * ask, beside the offer to try again. `stoppedAt` names the agent the run
 * stops at when that is another one: the run asks nothing until the person
 * goes on there. */
export function usePaneAgentUpdate(agentId: string | undefined): {
	offer?: AgentUpdateCandidate;
	held?: AgentUpdateRow;
	refused?: AgentUpdateRow;
	stoppedAt?: string;
} {
	const offer = useAgentUpdateOffer(agentId);
	const row = useSyncExternalStore(subscribeAgentUpdateRun, () =>
		agentId === undefined
			? undefined
			: getAgentUpdateRun().rows.find((one) => one.agentId === agentId),
	);
	const held = useSyncExternalStore(subscribeAgentUpdateRun, () =>
		agentId === undefined ? undefined : agentUpdateRowInHand(agentId),
	);
	const stoppedAt = useSyncExternalStore(subscribeAgentUpdateRun, () => {
		const run = getAgentUpdateRun();
		return run.stoppedAt === null || run.stoppedAt === agentId
			? undefined
			: run.rows.find((one) => one.agentId === run.stoppedAt)?.name;
	});
	if (held) return { held, ...(stoppedAt ? { stoppedAt } : {}) };
	return offer && row?.state.kind === "refused"
		? { offer, refused: row }
		: { offer };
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
 * than the installed one, as Update agents counts it. Reads only the agent,
 * its project and its session, so a pane wakes for nothing else. */
function useAgentUpdateOffer(
	agentId: string | undefined,
): AgentUpdateCandidate | undefined {
	const version = useInstalledDureVersion();
	const [agent, project, session] = useStore(
		useShallow((state) => {
			const found =
				agentId === undefined
					? undefined
					: state.agents.find((one) => one.id === agentId);
			return [
				found,
				found && state.projects.find((one) => one.id === found.projectId),
				found && agentSessionSummary(found, state.hmuxSessionMetadata),
			] as const;
		}),
	);
	return useMemo(
		() =>
			version === null || agent === undefined
				? undefined
				: olderLocalAgent(agent, project, session, version),
		[version, agent, project, session],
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

/** Whether "Update agents after each update" is on, and how to set it. */
export function useAgentUpdateAutomatic(): [boolean, (on: boolean) => void] {
	const on = useStore((state) => state.uiPrefs.agentUpdateAutomatic === true);
	const setUiPrefs = useStore((state) => state.setUiPrefs);
	return [on, (next) => setUiPrefs({ agentUpdateAutomatic: next })];
}

/** Whether the backend on this computer can restart agents so that their
 * scheduled tasks hold them; null while that is read. */
export function useAutomaticAgentUpdateSupport(): boolean | null {
	const [supported, setSupported] = useState<boolean | null>(null);
	useEffect(() => {
		let disposed = false;
		void listDureBackendProfiles().then(
			(profiles) => {
				if (!disposed) setSupported(automaticAgentUpdateSupported(profiles));
			},
			() => {
				if (!disposed) setSupported(false);
			},
		);
		return () => {
			disposed = true;
		};
	}, []);
	return supported;
}

/** The "Update agents after each update" switch, as Settings and the list
 * show it: it turns on only where the backend can wait for scheduled tasks,
 * and says so where it can't. */
export function useAgentUpdateAutomaticSwitch(): {
	checked: boolean;
	disabled: boolean;
	unsupported: boolean;
	onCheckedChange: (on: boolean) => void;
} {
	const [on, setOn] = useAgentUpdateAutomatic();
	const supported = useAutomaticAgentUpdateSupport();
	return {
		checked: on && supported === true,
		disabled: supported !== true,
		unsupported: supported === false,
		onCheckedChange: setOn,
	};
}

/** While "Update agents after each update" is on and the backend can wait
 * for scheduled tasks, the run takes each agent on an older Dure by itself,
 * once per app session. The main window runs this once. */
export function useAutomaticAgentUpdate(): void {
	const [on] = useAgentUpdateAutomatic();
	const supported = useAutomaticAgentUpdateSupport();
	const older = useOlderAgents();
	useEffect(() => {
		if (on && supported === true) {
			startAutomaticAgentUpdate(older, agentUpdateBackend);
		}
	}, [on, supported, older]);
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
