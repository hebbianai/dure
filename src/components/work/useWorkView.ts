// Store wiring for the Work view's list. Who manages whom comes from the
// relation owner, who needs a person and what has a result from the Next up
// order (with the Work view's own window, the local day), what ended from the
// display state each row's dot shows, what is idle from when each entry came
// to rest, which the window's rest watch records whether or not a list is
// open (agentRestWatch), and plain shell panes from the Spaces rows, which
// already find them. The list arrangement itself is workViewList.
import { useMemo } from "react";
import { useAgentsActivityAt } from "@/components/agents/useAgentActivityAt";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import {
	useAgentRevealSpaceNames,
	useNextUp,
} from "@/components/agents/useNextUp";
import { useStableRows } from "@/components/common/useStableRows";
import { useClockValue, useLocalDayTick } from "@/components/spaces/useNowTick";
import { type SpaceRow, useSpaces } from "@/components/spaces/useSpaces";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type AgentRestFacts,
	isIdle,
	type RestSighting,
	restingSince,
} from "@/lib/agents/agentIdle";
import { useAgentRests } from "@/lib/agents/agentRestWatch";
import type {
	AgentRowFacts,
	AgentRowManagedSummary,
} from "@/lib/agents/agentRowModel";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import type { NeedsPersonReason } from "@/lib/agents/needsPerson";
import { isShellNodeKey } from "@/lib/agents/relations/shellRelationNodes";
import { t } from "@/lib/i18n";
import { canResumeEndedAgent } from "@/lib/sessions/managed/endedAgentResumability";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { repositoryNameHint } from "@/lib/spaces/repositoryNameHint";
import { type WorkViewList, workViewList } from "@/lib/work/workViewList";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";

/** A plain shell — the Hmux Session plain shell panes show — with a
 * provider found running in it, or that agents were started from. It has
 * no Agent record, so it has no conversation or large window: only its pane,
 * and the agents it started. */
export type WorkShellEntry = {
	/** Its relation node (`shellNodeKey`). */
	readonly key: string;
	/** The first pane that shows it, and that pane's terminal session, which
	 * the rest watch follows. */
	readonly desktopId: string;
	readonly panelId: string;
	readonly sessionId: string;
	readonly title: string;
	/** Its mark's state, which every shell row has (shellPaneMark). */
	readonly state: AgentDisplayState;
	/** Whether the Host reported that state (a provider's state or an exit).
	 * False for a plain shell known only to be running. */
	readonly stateReported: boolean;
	/** Whether a provider runs in it. A shell without one is listed only for
	 * the agents it started, so it has no state of its own to end with. */
	readonly runsProvider: boolean;
	/** When it was last active, as its Spaces row shows. */
	readonly activityAt?: number;
	readonly needsPerson?: NeedsPersonReason;
	readonly projectId?: string;
	readonly projectName?: string;
	readonly spaceName?: string;
	/** The server it is on, as its Spaces row names it. */
	readonly computer?: string;
};

export interface WorkView {
	readonly list: WorkViewList;
	readonly shells: ReadonlyMap<string, WorkShellEntry>;
	/** The Space each listed Agent's pane is in; none without a pane. */
	readonly spaceNames: ReadonlyMap<string, string>;
	/** Start of the local day: the window of "Has a result today". */
	readonly dayStart: number;
}

function shellEntries(
	rows: readonly SpaceRow[],
	relations: AgentRelations,
): WorkShellEntry[] {
	const entries = new Map<string, WorkShellEntry>();
	for (const row of rows) {
		const key = row.relationKey;
		// Two panes can show one shell; its first pane stands for it.
		if (
			!key ||
			!isShellNodeKey(key) ||
			!row.shellState ||
			row.hidden ||
			entries.has(key)
		) {
			continue;
		}
		const runsProvider = Boolean(row.provider);
		if (!runsProvider && relations.managedBy(key).length === 0) continue;
		entries.set(key, {
			key,
			desktopId: row.desktopId,
			panelId: row.key,
			sessionId: row.sessionId,
			title: row.title,
			state: row.shellState,
			stateReported: row.shellStateReported === true,
			runsProvider,
			...(row.activityAt === undefined ? {} : { activityAt: row.activityAt }),
			...(row.needsPerson ? { needsPerson: row.needsPerson } : {}),
			...(row.repositoryId ? { projectId: row.repositoryId } : {}),
			...(row.projectId && row.projectName
				? { projectName: row.projectName }
				: {}),
			...(row.desktopName ? { spaceName: row.desktopName } : {}),
			...(row.computer ? { computer: row.computer } : {}),
		});
	}
	return [...entries.values()];
}

/** What a plain shell's row reports, the way every row does: its mark and,
 * when the needs-person rule flags it, why, and what the agents started from
 * it amount to when the row sums them up. */
export function workShellRowFacts(
	shell: WorkShellEntry,
	managed?: AgentRowManagedSummary,
): AgentRowFacts {
	return {
		agentId: shell.key,
		title: shell.title,
		state: shell.state,
		...(shell.stateReported ? {} : { stateUnreported: true as const }),
		...(shell.needsPerson ? { needsPerson: { reason: shell.needsPerson } } : {}),
		...(shell.projectName ? { projectName: shell.projectName } : {}),
		...(shell.spaceName ? { spaceName: shell.spaceName } : {}),
		...(shell.computer
			? { location: t("agents.row.runsOn", { location: shell.computer }) }
			: {}),
		...(managed ? { managed } : {}),
	};
}

/** One shell pane's entry, for a view of that entry alone. */
export function useWorkShell(key: string): WorkShellEntry | undefined {
	const spaceRows = useSpaces();
	const relations = useAgentRelations();
	return useMemo(
		() => shellEntries(spaceRows, relations).find((shell) => shell.key === key),
		[spaceRows, relations, key],
	);
}

export function useWorkView(): WorkView {
	const agents = useStore((state) => state.agents);
	const projects = useStore((state) => state.projects);
	const sshHosts = useStore((state) => state.sshHosts);
	const relations = useAgentRelations();
	const dayStart = useLocalDayTick();
	const nextUp = useNextUp(dayStart);
	const spaceRows = useSpaces();
	const depth = useWorkViewStore((state) => state.depth);
	const grouping = useWorkViewStore((state) => state.grouping);
	const displayStates = useAgentAttention((state) => state.displayStates);
	const lifecycles = useStore((state) => state.agentActivity);
	const activityTimes = useAgentsActivityAt(agents);
	const agentRests = useAgentRests((state) => state.agents);
	const sessionRests = useAgentRests((state) => state.sessions);

	// A prompt can change a Spaces row without changing any listed shell
	// or the idle fold. Keep those inputs stable across such updates.
	const shells = useStableRows(
		useMemo(() => shellEntries(spaceRows, relations), [spaceRows, relations]),
	);
	const agentIds = useMemo(() => agents.map((agent) => agent.id), [agents]);
	const spaceNames = useAgentRevealSpaceNames(agentIds, "pane");
	// Keyed on its content, so a dot that changes without ending an agent
	// does not rebuild the list.
	const endedKeys = [
		...agentIds.filter((id) => displayStates[id] === "exited"),
		...shells.flatMap((shell) => (shell.state === "exited" ? [shell.key] : [])),
	].join("\n");
	const ended = useMemo(
		() => (endedKeys ? endedKeys.split("\n") : []),
		[endedKeys],
	);
	const unresumableKeys = agents
		.filter(
			(agent) =>
				displayStates[agent.id] === "exited" &&
				!canResumeEndedAgent(agent, projects),
		)
		.map((agent) => agent.id)
		.join("\n");
	const unresumable = useMemo(
		() => (unresumableKeys ? unresumableKeys.split("\n") : []),
		[unresumableKeys],
	);
	// When each resting entry came to rest: the window's sighting with what
	// the entry reads now. A shell with no provider has no state of its own:
	// the list reads it from what it started.
	const restTimes = useMemo(() => {
		const times = new Map<string, number>();
		const note = (
			facts: AgentRestFacts,
			sighting: RestSighting | undefined,
		) => {
			const since = restingSince(facts, sighting);
			if (since !== undefined) times.set(facts.key, since);
		};
		for (const agent of agents) {
			note(
				{
					key: agent.id,
					state: displayStates[agent.id],
					lifecycle: lifecycles[agent.id],
					activityAt: activityTimes.get(agent),
				},
				agentRests[agent.id],
			);
		}
		for (const shell of shells) {
			if (!shell.runsProvider) continue;
			note(
				{ key: shell.key, state: shell.state, activityAt: shell.activityAt },
				sessionRests[shell.sessionId],
			);
		}
		return times;
	}, [
		agents,
		displayStates,
		lifecycles,
		activityTimes,
		agentRests,
		shells,
		sessionRests,
	]);
	// Only the idle keys are read off the clock, so a tick re-renders the list
	// only when an entry turns idle or stops being idle.
	const idleKeys = useClockValue((now) =>
		[...restTimes]
			.flatMap(([key, since]) => (isIdle(since, now) ? [key] : []))
			.join("\n"),
	);
	const idle = useStableRows(
		useMemo(
			() =>
				idleKeys.split("\n").flatMap((key) => {
					const since = restTimes.get(key);
					return since === undefined ? [] : [{ key, restingSince: since }];
				}),
			[idleKeys, restTimes],
		),
	);
	const list = useMemo(
		() =>
			workViewList({
				agents: agents.map((agent) => ({
					key: agent.id,
					projectId: projectIndexFor(projects).repositoryId(agent.projectId),
				})),
				shells,
				relations,
				needsYou: nextUp.needsYou.map((entry) => entry.agentId),
				resultsToday: nextUp.results.map((entry) => entry.agentId),
				ended,
				unresumable,
				idle,
				projects: projects.map(({ id, name }) => ({
					id,
					name,
					hint: repositoryNameHint(id, projects, sshHosts),
				})),
				depth,
				grouping,
			}),
		[agents, shells, relations, nextUp, ended, unresumable, idle, projects, sshHosts, depth, grouping],
	);
	return useMemo(
		() => ({
			list,
			shells: new Map(shells.map((shell) => [shell.key, shell])),
			spaceNames,
			dayStart,
		}),
		[list, shells, spaceNames, dayStart],
	);
}
