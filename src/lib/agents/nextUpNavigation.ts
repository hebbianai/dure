import type { DockviewApi } from "dockview-react";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	deriveNextUp,
	type NextUp,
	nextUpEntries,
	nextUpTarget,
} from "@/lib/agents/nextUp";
import { showSchedules } from "@/lib/automations/showSchedules";
import { workOpeningOf } from "@/lib/work/agentInWork";
import { startingAgent, useFailedStarts } from "@/lib/work/failedStartStore";
import { openWorkRow } from "@/lib/work/openWorkRow";
import { openAgentInWork } from "@/lib/work/openWorkConversation";
import { withWaitingSchedules } from "@/lib/work/workNeedsPerson";
import { readWorkNeedsPerson } from "@/lib/work/workRows";
import { openAgentPanelOnDesktop } from "@/lib/workspace/dock";
import { dockPanelReference } from "@/lib/workspace/dock/dockPanelParameters";
import { getDockview, mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { agentIdFromPane } from "@/lib/workspace/layout/agentPaneParameters";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import {
	type HiddenPaneRecord,
	useHiddenPanes,
} from "@/lib/workspace/pane/hiddenPanesStore";
import { useStore } from "@/store";

type AgentRevealTarget =
	| { kind: "pane"; desktopId: string; panelId: string }
	| { kind: "open"; desktopId: string };

export interface AgentRevealFacts {
	activeSpaceId: string;
	spaces: readonly { readonly id: string }[];
	layouts: Readonly<Record<string, unknown>>;
	hidden: Readonly<Record<string, HiddenPaneRecord>>;
	mounted?: Iterable<readonly [string, Pick<DockviewApi, "panels">]>;
}

/** Where revealing each agent lands, by the rule its Spaces row follows: its
 * pane wherever it lives (the active Space first), its hidden pane restored
 * in place, or a new pane in the active Space when it has none. Pane
 * locations are read once for the whole batch. */
export function agentRevealTargets(
	agentIds: readonly string[],
	{
		activeSpaceId,
		spaces,
		layouts,
		hidden,
		mounted = mountedDockviewEntries(),
	}: AgentRevealFacts,
): Map<string, AgentRevealTarget> {
	const spaceIds = new Set(spaces.map((space) => space.id));
	const locations = agentPaneLocations(layouts, mounted).filter((pane) =>
		spaceIds.has(pane.desktopId),
	);
	const targets = new Map<string, AgentRevealTarget>();
	for (const agentId of agentIds) {
		// A hidden pane stays mounted, but only the agent opener restores it and
		// retires its hidden record, so it is not a pane to focus. A record whose
		// Space is gone has nowhere to restore to.
		const record = hidden[agentId];
		const panes = locations.filter(
			(pane) => pane.agentId === agentId && pane.panelId !== record?.paneId,
		);
		const pane =
			panes.find((candidate) => candidate.desktopId === activeSpaceId) ??
			panes[0];
		targets.set(
			agentId,
			pane
				? { kind: "pane", desktopId: pane.desktopId, panelId: pane.panelId }
				: {
						kind: "open",
						desktopId:
							record && spaceIds.has(record.desktopId)
								? record.desktopId
								: activeSpaceId,
					},
		);
	}
	return targets;
}

function currentRevealFacts(): AgentRevealFacts {
	const state = useStore.getState();
	return {
		activeSpaceId: state.activeSpaceId,
		spaces: state.spaces,
		layouts: state.layouts,
		hidden: useHiddenPanes.getState().hidden,
	};
}

/** Resolve once when opening a window, without focusing or restoring a pane. */
export function agentSourcePaneOwnerId(agentId: string): string | undefined {
	const target = agentRevealTargets([agentId], currentRevealFacts()).get(agentId);
	return target?.kind === "pane" ? `${target.desktopId}:${target.panelId}` : undefined;
}

/** Brings an agent forward. Bringing its pane into view is also what
 * acknowledges its unread episode. */
export function revealAgent(agentId: string): boolean {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	const target = agentRevealTargets([agentId], currentRevealFacts()).get(agentId);
	if (!agent || !target) return false;
	if (target.kind === "pane") navigateToPanel(target.desktopId, target.panelId);
	else openAgentPanelOnDesktop(target.desktopId, agent);
	return true;
}

/** Opens an agent that waits for the person, from its alert, the list of what
 * waits or its shortcut: its row in Work, with the card that takes the answer
 * (#3113), or with its own terminal where only that does (#4173). An agent
 * that names no runtime of its own has only its pane, one that has not started
 * only its row (#3532), and a schedule that waits its row in Automations. */
export function openWaitingAgent(agentId: string): boolean {
	const state = useStore.getState();
	const agent = state.agents.find((candidate) => candidate.id === agentId);
	const opening = agent && workOpeningOf(agent, state.sessionAgentRuntimeState[agent.sessionId]);
	if (opening) {
		void openAgentInWork(agent, opening);
		return true;
	}
	if (!agent) {
		const starts = useFailedStarts.getState();
		const starting = startingAgent(starts, agentId);
		if (!starting) {
			if (!starts.schedules.has(agentId)) return false;
			showSchedules();
			return true;
		}
		void openWorkRow({ key: starting.key });
		return true;
	}
	return revealAgent(agentId);
}

/** The next-up order as the stores hold it now, for readers outside React. */
export function readNextUp(): NextUp {
	const attention = useAgentAttention.getState();
	const agentIds = useStore.getState().agents.map((agent) => agent.id);
	return deriveNextUp({
		agentIds,
		// It leads to Work's rows, and the Dock counts it: what they wait on,
		// and the schedules that wait.
		needsPerson: withWaitingSchedules(readWorkNeedsPerson(), useFailedStarts.getState().schedules, agentIds),
		displayStates: attention.displayStates,
		turns: attention.turns,
		readMarks: attention.readMarks,
		watchedFinishes: attention.watchedFinishes,
		episodeKinds: attention.episodeKinds,
		episodeAt: attention.episodeAt,
	});
}

/** Whether anything is waiting in the next-up order. */
export function hasNextUp(): boolean {
	return nextUpEntries(readNextUp()).length > 0;
}

/** Where the last press went, from which focus. One with no pane, such as a
 * schedule, leaves the focus where it was. */
let lastPress: { readonly focused: string | undefined; readonly agentId: string } | undefined;

/** Goes to the agent after the focused one in the next-up order, or after the
 * one the last press went to while the focus hasn't moved. False when nothing
 * is waiting, so the caller can leave the key alone. */
export function goToNextUp(): boolean {
	const entries = nextUpEntries(readNextUp());
	const focused = focusedAgentId();
	const last = lastPress?.focused === focused ? lastPress?.agentId : undefined;
	const target = nextUpTarget(entries, entries.some(({ agentId }) => agentId === last) ? last : focused);
	lastPress = target && { focused, agentId: target.agentId };
	return target ? openWaitingAgent(target.agentId) : false;
}

function focusedAgentId(): string | undefined {
	const panel = getDockview(useStore.getState().activeSpaceId)?.activePanel;
	return panel ? agentIdFromPane(dockPanelReference(panel)) : undefined;
}
