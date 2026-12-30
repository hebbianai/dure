import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { nativeRehostApplying } from "@/lib/agents/agentRuntimeLaunchPresentation";
import { useNativeRehostApplying } from "@/lib/agents/terminalLaunchPresentation";
import { useEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import { useAgentDisplayState } from "@/components/agents/useAgentDisplayState";
import {
	readAgentHostBuilds,
	readAgentHostBuildsAtPass,
	useAgentHostBuildStore,
} from "@/lib/agents/agentHostBuildRead";
import {
	type AgentUpdateCandidate,
	agentRestart,
	agentUpdateListOrder,
	agentUpdateReleases,
	olderAgent,
	olderAgents,
	restingState,
	resumeWaitsForAnswer,
	uncheckedServers,
} from "@/lib/agents/agentUpdate";
import {
	automaticAgentUpdateCandidates,
	automaticAgentUpdateSupported,
} from "@/lib/agents/agentUpdateAutomatic";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import {
	type AgentUpdateNotNow,
	answerNotNow,
} from "@/lib/agents/agentUpdateNotNow";
import {
	type AgentUpdateRow,
	type AgentUpdateRunState,
	agentUpdateRowInHand,
	getAgentUpdateRun,
	startAutomaticAgentUpdate,
	subscribeAgentUpdateRun,
} from "@/lib/agents/agentUpdateRun";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The run as Update agents shows it: an agent the person only restarts is
 * there as its finished update, or not at all. */
export function useAgentUpdateRun(): AgentUpdateRunState {
	const run = useSyncExternalStore(subscribeAgentUpdateRun, getAgentUpdateRun);
	const rows = useMemo(
		() => run.rows.flatMap((row) => (row.restart ? (row.finished ?? []) : row)),
		[run.rows],
	);
	const waiting = useStore(
		useShallow(({ agents, sessionAgentRuntimeState }) =>
			rows.map((row) => resumeWaitsForAnswer(row, agents, sessionAgentRuntimeState)),
		),
	);
	return useMemo(
		() => ({
			...run,
			rows: rows.map((row, index): AgentUpdateRow =>
				row.state.kind === "updated" && waiting[index]
					? { ...row, state: { ...row.state, waitingForAnswer: true } }
					: row,
			),
		}),
		[run, rows, waiting],
	);
}

/** The release each backend starts Hosts on, by backend profile, for the
 * backends a restart reaches it on (`agentUpdateReleases`), as the main
 * window's backend watch last read them. The same object until one changes,
 * though each watch pass makes new lists. */
function useAgentUpdateReleases(): Readonly<Record<string, string>> {
	const key = useBackendCompatibilityStore((state) =>
		JSON.stringify(
			Object.entries(
				agentUpdateReleases(state.localBackend, state.backends, state.profiles),
			).sort(([left], [right]) => left.localeCompare(right)),
		),
	);
	return useMemo(
		() => Object.fromEntries(JSON.parse(key) as [string, string][]),
		[key],
	);
}

/** The names of the servers with agents whose Dure Update agents couldn't
 * read (`uncheckedServers`): the name the person gave each SSH Host, as
 * the pane header shows it. */
export function useUncheckedServers(): string[] {
	const releases = useAgentUpdateReleases();
	const reads = useAgentHostBuildStore((state) => state.backends);
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	return useMemo(
		() =>
			uncheckedServers(agents, projects, reads, releases).map(
				(hostId) => sshHosts.find((host) => host.id === hostId)?.name ?? hostId,
			),
		[agents, projects, reads, releases, sshHosts],
	);
}

/** The name the person gave the SSH Host `hostId`, as the pane header shows
 * it; undefined for an agent on this computer. */
export function useServerName(hostId: string | undefined): string | undefined {
	return useStore((state) =>
		hostId === undefined
			? undefined
			: (state.sshHosts.find((host) => host.id === hostId)?.name ?? hostId),
	);
}

/** Asks each backend again which Dure its agents' Hosts run, at the moments
 * a read may start: once its release is known and each time it changes, when
 * the list opens, and at the backend watch's next pass after a read that
 * failed or left an agent unprobed. The main window runs this once. */
export function useAgentHostBuildReads(): void {
	const releases = useAgentUpdateReleases();
	const pass = useBackendCompatibilityStore((state) => state.profiles);
	const listOpen = useSyncExternalStore(
		subscribeAgentUpdateRun,
		() => getAgentUpdateRun().dialogOpen,
	);
	// Each watch pass is a moment to read a backend whose last read asks for it.
	useEffect(() => {
		for (const [profileId, release] of Object.entries(releases)) {
			readAgentHostBuildsAtPass(profileId, release);
		}
	}, [releases, pass]);
	// Only the list's opening is a moment to read; a release that changes
	// while it is open is read above.
	useEffect(() => {
		if (!listOpen) return;
		for (const profileId of Object.keys(releases)) {
			void readAgentHostBuilds(profileId);
		}
	}, [listOpen]);
}

/** What `agentId`'s pane says while the agent moves to a newer Dure:
 * - Update agents restarts it: from the end of its old session until the
 *   restart is answered, in place of saying that it ended. Before the backend
 *   stops it the agent runs as it was, and one the backend refuses never
 *   ends, so neither shows it.
 * - The person restarts it: the same span, in its own words.
 * - Its pane's Refresh replaces the Host of an agent on an older Dure: while
 *   that request is out.
 * Null otherwise; the pane's own rehost then says what it does. */
export function useAgentUpdatingLine(
	agentId: string,
	paneId: string,
	restartText: string | undefined,
): string | null {
	const runTo = useSyncExternalStore(
		subscribeAgentUpdateRun,
		() =>
			getAgentUpdateRun().rows.find(
				(row) =>
					row.agentId === agentId &&
					row.state.kind === "updating" &&
					!row.restart,
			)?.toVersion ?? null,
	);
	const restarting = useSyncExternalStore(subscribeAgentUpdateRun, () =>
		getAgentUpdateRun().rows.some(
			(row) =>
				row.agentId === agentId && row.state.kind === "updating" && row.restart,
		),
	);
	const ended = useStore((state) => state.agentActivity[agentId] === "exited");
	const rehosting = usePaneActionPending(paneId, "rehost");
	const offer = useAgentUpdateOffer(rehosting ? agentId : undefined);
	// The release its request started for: the agent stops counting as older
	// once the new Host is recorded, a moment before the request settles.
	const paneTo = useRef<string | null>(null);
	paneTo.current = rehosting ? (offer?.toVersion ?? paneTo.current) : null;
	if (ended && (restartText || restarting))
		return restartText ?? t("agents.restart.restarting");
	const version = runTo !== null && ended ? runTo : paneTo.current;
	return version === null ? null : t("agents.update.paneUpdating", { version });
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

/** Read the same turn, update offer and pending row for every restart menu.
 * Resume owns a stopped agent and repair owns a parked one. */
export function useAgentRestart(agent: Agent) {
	const releases = useAgentUpdateReleases();
	const project = useStore((state) =>
		state.projects.find((one) => one.id === agent.projectId),
	);
	const { state: shown, observed } = useAgentDisplayState(agent);
	const rehost = useNativeRehostApplying(agent);
	const parked = useStore((state) => !!state.agentRuntimeRepair[agent.id]);
	const { offer, held } = usePaneAgentUpdate(agent.id);
	const runtime = useStore((state) => state.sessionAgentRuntimeState[agent.sessionId]);
	return {
		state: observed ? shown : undefined,
		runtime,
		// A deferred pane action can outlive its menu's subscription.
		readLatest() {
			const latest = useStore.getState();
			return {
				state: useAgentAttention.getState().displayStates[agent.id] ?? latest.agentActivity[agent.id],
				runtime: latest.sessionAgentRuntimeState[agent.sessionId],
			};
		},
		held,
		offer,
		restart: held || rehost || (observed && shown === "exited") || parked
			? undefined : agentRestart(agent, project, releases),
	};
}

/** The terminal agents whose Host, as their backend last listed it, runs an
 * older Dure than that backend starts Hosts on, by name; none until that is
 * known. Only the list includes restarting agents, for display. */
export function useOlderAgents(includeRestarting = false): AgentUpdateCandidate[] {
	const releases = useAgentUpdateReleases();
	const reads = useAgentHostBuildStore((state) => state.backends);
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const presentations = useStore((state) => state.agentRuntimeLaunchPresentation);
	return useMemo(
		() => olderAgents(
			includeRestarting ? agents : agents.filter((agent) => !nativeRehostApplying(agent, presentations[agent.id])),
			projects, reads, releases,
		),
		[releases, reads, agents, projects, presentations, includeRestarting],
	);
}

/** The agents whose large windows can have something to show. Use the
 * unfiltered rows here so a restart remains visible as the Host changes. */
export function useAgentUpdateSources(older: AgentUpdateCandidate[]): Agent[] {
	const rows = useSyncExternalStore(
		subscribeAgentUpdateRun,
		() => getAgentUpdateRun().rows,
	);
	const agents = useStore((state) => state.agents);
	return useMemo(() => {
		const ids = new Set([...older, ...rows].map((row) => row.agentId));
		return agents.filter((agent) => ids.has(agent.id));
	}, [agents, older, rows]);
}

/** The update `agentId`'s pane offers: while the agent runs an older Dure
 * than its backend starts Hosts on, as Update agents counts it. Reads only
 * the agent, its project and the backends' reads, so a pane wakes for
 * nothing else. */
function useAgentUpdateOffer(
	agentId: string | undefined,
): AgentUpdateCandidate | undefined {
	const releases = useAgentUpdateReleases();
	const reads = useAgentHostBuildStore((state) => state.backends);
	const [agent, project] = useStore(
		useShallow((state) => {
			const found =
				agentId === undefined
					? undefined
					: state.agents.find((one) => one.id === agentId);
			if (found && nativeRehostApplying(found, state.agentRuntimeLaunchPresentation[found.id])) {
				return [undefined, undefined] as const;
			}
			return [
				found,
				found && state.projects.find((one) => one.id === found.projectId),
			] as const;
		}),
	);
	return useMemo(
		() =>
			agent === undefined
				? undefined
				: olderAgent(agent, project, reads, releases),
		[releases, reads, agent, project],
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

/** The list: the run's agents as they ended or stand, and the agents that
 * run an older Dure and aren't in it, as their Hosts read, in the list's
 * one order (`agentUpdateListOrder`). */
export function useAgentUpdateRows(
	run: AgentUpdateRunState,
	older: readonly AgentUpdateCandidate[],
): Array<AgentUpdateRow & { restarting?: Agent }> {
	const resting = useRestingRows(older);
	const sshHosts = useStore((state) => state.sshHosts);
	const agents = useStore((state) => state.agents);
	const presentations = useStore((state) => state.agentRuntimeLaunchPresentation);
	// A Host can fall out of the build list before its operation ends.
	// Retain its version labels for display only, never as update candidates.
	const previous = useRef<readonly AgentUpdateRow[]>([]);
	const rows = useMemo(() => {
		const listed = new Map<string, AgentUpdateRow & { restarting?: Agent }>();
		for (const row of resting) listed.set(row.agentId, row);
		for (const row of run.rows) listed.set(row.agentId, row);
		for (const agent of agents) {
			if (!nativeRehostApplying(agent, presentations[agent.id])) continue;
			const profileId = managedBackendProfileId(agent);
			const matches = (row: AgentUpdateRow) =>
				row.agentId === agent.id &&
				row.sessionId === agent.sessionId &&
				row.profileId === profileId;
			const row =
				run.rows.find(matches) ??
				resting.find(matches) ??
				previous.current.find(matches);
			if (!row) continue;
			listed.set(agent.id, {
				...row,
				restarting: agent,
				state: {
					kind: "waiting",
					reason: null,
					message: "",
				},
			});
		}
		return agentUpdateListOrder(
			[...listed.values()],
			(hostId) => sshHosts.find((host) => host.id === hostId)?.name ?? hostId,
		);
	}, [run.rows, resting, sshHosts, agents, presentations]);
	useEffect(() => {
		previous.current = rows;
	}, [rows]);
	return rows;
}

/** Whether "Update agents after each update" is on, and how to set it. */
function useAgentUpdateAutomatic(): [boolean, (on: boolean) => void] {
	const on = useStore((state) => state.uiPrefs.agentUpdateAutomatic === true);
	const setUiPrefs = useStore((state) => state.setUiPrefs);
	return [on, (next) => setUiPrefs({ agentUpdateAutomatic: next })];
}

/** Whether the backend on this computer can restart agents so that their
 * scheduled tasks hold them, as the main window's backend watch last read
 * it; null until it has read this computer's backend. */
function useAutomaticAgentUpdateSupport(): boolean | null {
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	return automaticAgentUpdateSupported(profiles);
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

/** The run takes the agents on an older Dure that were asked to end their
 * background work, and every one while "Update agents after each update" is
 * on and the backend can wait for scheduled tasks: a server's agent only when
 * that server can wait for them too. The main window runs this once. */
export function useAutomaticAgentUpdate(older: AgentUpdateCandidate[]): void {
	const [on] = useAgentUpdateAutomatic();
	const supported = useAutomaticAgentUpdateSupport();
	const all = on && supported === true;
	const profiles = useBackendCompatibilityStore((state) => state.profiles);
	useEffect(
		() =>
			startAutomaticAgentUpdate(
				automaticAgentUpdateCandidates(
					older,
					profiles,
					agentUpdateBackend.asks(),
				),
				agentUpdateBackend,
				all,
			),
		[all, older, profiles],
	);
}

/** What the card was answered "Not now" for, on each backend, and how to
 * answer it for the agents it offers. */
export function useAgentUpdateNotNow(): [
	AgentUpdateNotNow | undefined,
	(offered: readonly AgentUpdateCandidate[]) => void,
] {
	const notNow = useStore((state) => state.uiPrefs.agentUpdateNotNow);
	const setUiPrefs = useStore((state) => state.setUiPrefs);
	return [
		notNow,
		(offered) =>
			setUiPrefs({
				agentUpdateNotNow: answerNotNow(
					useStore.getState().uiPrefs.agentUpdateNotNow,
					offered,
				),
			}),
	];
}
