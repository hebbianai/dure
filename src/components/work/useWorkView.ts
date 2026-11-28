// Store wiring for the Work view's list. Who manages whom comes from the
// relation owner, who needs a person and what has a result from the Next up
// order (with the Work view's own window, the local day), what ended from the
// display state each row's dot shows, and plain shell panes from the Spaces
// rows, which already find them. The list arrangement itself is
// workViewList.
import { useMemo } from "react";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import {
	useAgentRevealSpaceNames,
	useNextUp,
} from "@/components/agents/useNextUp";
import { useLocalDayTick } from "@/components/spaces/useNowTick";
import { type SpaceRow, useSpaces } from "@/components/spaces/useSpaces";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type {
	AgentRowFacts,
	AgentRowManagedSummary,
} from "@/lib/agents/agentRowModel";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentRelations } from "@/lib/agents/relations/agentRelations";
import type { NeedsPersonReason } from "@/lib/agents/needsPerson";
import { isShellNodeKey } from "@/lib/agents/relations/shellRelationNodes";
import { type ShellRowMark, shellRowMark } from "@/lib/spaces/shellRow";
import { type WorkViewList, workViewList } from "@/lib/work/workViewList";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";

/** A plain shell — the Hmux Session plain shell panes show — with a
 * provider found running in it, or that agents were started from. It has
 * no Agent record, so it has no conversation or large window: only its pane,
 * and the agents it started. */
export interface WorkShellEntry {
	/** Its relation node (`shellNodeKey`). */
	readonly key: string;
	/** The first pane that shows it. */
	readonly desktopId: string;
	readonly panelId: string;
	readonly title: string;
	/** Its mark, which every shell row has. */
	readonly mark: ShellRowMark;
	/** Whether a provider runs in it. A shell without one is listed only for
	 * the agents it started, so it has no state of its own to end with. */
	readonly runsProvider: boolean;
	readonly needsPerson?: NeedsPersonReason;
	readonly projectId?: string;
	readonly projectName?: string;
	readonly spaceName?: string;
}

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
		if (!key || !isShellNodeKey(key) || row.hidden || entries.has(key)) {
			continue;
		}
		const runsProvider = Boolean(row.provider);
		if (!runsProvider && relations.managedBy(key).length === 0) continue;
		entries.set(key, {
			key,
			desktopId: row.desktopId,
			panelId: row.key,
			title: row.title,
			mark: shellRowMark({
				displayState: row.displayState as AgentDisplayState | undefined,
				sessionEnded: row.hmuxSessionEnded,
			}),
			runsProvider,
			...(row.needsPerson ? { needsPerson: row.needsPerson } : {}),
			...(row.projectId ? { projectId: row.projectId } : {}),
			...(row.projectId && row.projectName
				? { projectName: row.projectName }
				: {}),
			...(row.desktopName ? { spaceName: row.desktopName } : {}),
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
		state: shell.mark.state,
		...(shell.mark.reported ? {} : { stateUnreported: true }),
		...(shell.needsPerson ? { needsPerson: { reason: shell.needsPerson } } : {}),
		...(shell.projectName ? { projectName: shell.projectName } : {}),
		...(shell.spaceName ? { spaceName: shell.spaceName } : {}),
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
	const relations = useAgentRelations();
	const dayStart = useLocalDayTick();
	const nextUp = useNextUp(dayStart);
	const spaceRows = useSpaces();
	const depth = useWorkViewStore((state) => state.depth);
	const grouping = useWorkViewStore((state) => state.grouping);
	const displayStates = useAgentAttention((state) => state.displayStates);

	const shells = useMemo(
		() => shellEntries(spaceRows, relations),
		[spaceRows, relations],
	);
	const agentIds = useMemo(() => agents.map((agent) => agent.id), [agents]);
	const spaceNames = useAgentRevealSpaceNames(agentIds, "pane");
	// Keyed on its content, so a dot that changes without ending an agent
	// does not rebuild the list.
	const endedKeys = [
		...agentIds.filter((id) => displayStates[id] === "exited"),
		...shells.flatMap((shell) => (shell.mark.state === "exited" ? [shell.key] : [])),
	].join("\n");
	const ended = useMemo(
		() => (endedKeys ? endedKeys.split("\n") : []),
		[endedKeys],
	);
	const list = useMemo(
		() =>
			workViewList({
				agents: agents.map((agent) => ({
					key: agent.id,
					projectId: agent.projectId,
				})),
				shells,
				relations,
				needsYou: nextUp.needsYou.map((entry) => entry.agentId),
				resultsToday: nextUp.results.map((entry) => entry.agentId),
				ended,
				projects,
				depth,
				grouping,
			}),
		[agents, shells, relations, nextUp, ended, projects, depth, grouping],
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
