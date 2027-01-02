// The person's pin on an agent (#2651). It is kept in the record that holds
// pane pins (`pinnedPanes`), under a key of its own form, so every app that
// shares the kept state merges it key by key and an app from before agent
// pins keeps a key it doesn't know. The pin stays with the agent: Work shows
// it on the agent's row, and a pane that shows the agent reads and writes it
// in place of a pin of its own.
//
// Pinned-agent order (#5685) is kept in `pinnedPanes`'s own key insertion
// order rather than a second field: one owner holds both membership and order.
// Older apps already read `pinnedPanes` entries in order, so they read every
// pin and even show the reordered list, and keep that order on uncontended
// saves, pins, and unpins. Only when an older app itself resolves a concurrent
// three-way write conflict on `agent-ide` does its unordered record merge fall
// back to the base key order (keeping all pins intact). Current apps converge
// agent-pin key order separately from pane pins in `persistedAppStateConvergence`.
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { agentIdFromPane } from "@/lib/workspace/layout/agentPaneParameters";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import { type PinnedPanes, panePinKey } from "@/lib/workspace/pane/panePin";
import type { Agent } from "@/types";

// A pane's key starts with its Space's id (`desk-…`), or with `detached`
// outside one, so none starts with this.
const AGENT_PIN = "@agent:";

export type AgentPinPosition = "before" | "after";

/** An agent among all backends', as the Work list names its row: the backend
 * that runs it and its id there. */
interface PinnedAgent {
	readonly profile: string;
	readonly agentId: string;
}

export function agentPinKey(profile: string, agentId: string): string {
	return `${AGENT_PIN}${profile}\n${agentId}`;
}

/** The key of one of the app's agents: an agent no backend runs is keyed as
 * the local one's, as its row in the Work list is. */
export function agentPinKeyOf(agent: Agent): string {
	return agentPinKey(agentBackendProfileId(agent), agent.id);
}

function pinnedAgentOf(key: string): PinnedAgent | undefined {
	if (!key.startsWith(AGENT_PIN)) return undefined;
	const [profile, agentId, ...more] = key.slice(AGENT_PIN.length).split("\n");
	return profile && agentId && more.length === 0 ? { profile, agentId } : undefined;
}

export function isAgentPinKey(key: string): boolean {
	return pinnedAgentOf(key) !== undefined;
}

export function isAgentPinned(pinned: PinnedPanes, profile: string, agentId: string): boolean {
	return pinned[agentPinKey(profile, agentId)] === true;
}

/** The pinned agents' keys, in their stored order. */
export function pinnedAgentKeys(pinned: PinnedPanes): string[] {
	return Object.entries(pinned).flatMap(([key, on]) =>
		on === true && isAgentPinKey(key) ? [key] : [],
	);
}

/** The pinned agents, in their stored order. */
export function pinnedAgents(pinned: PinnedPanes): PinnedAgent[] {
	return Object.entries(pinned).flatMap(([key, on]) => (on === true ? (pinnedAgentOf(key) ?? []) : []));
}

/** One ordering for Work and the phone catalog, scoped to the same backend. */
export function agentPinOrder(pins: PinnedPanes) {
	const order = new Map(pinnedAgents(pins).map(({ profile, agentId }, at) => [agentPinKey(profile, agentId), at]));
	return (agent: Agent) => order.get(agentPinKeyOf(agent));
}

/** `pinned` with the agent pinned, last among the pinned ones, or not
 * pinned. An unpinned agent leaves no entry. */
export function withAgentPinned(
	pinned: PinnedPanes,
	profile: string,
	agentId: string,
	on: boolean,
): Record<string, boolean> {
	const key = agentPinKey(profile, agentId);
	const { [key]: _was, ...rest } = pinned;
	return on ? { ...rest, [key]: true } : rest;
}

/** `pinned` with the agent placed immediately before or after `target`,
 * pinning it at that spot if it was not pinned yet. Any pinned agent not
 * involved in the move (including offline, filtered, or truncated ones) and
 * every pane pin stays in its relative place. */
export function withAgentPinPlaced(
	pinned: PinnedPanes,
	profile: string,
	agentId: string,
	target: {
		readonly profile: string;
		readonly agentId: string;
		readonly position: AgentPinPosition;
	},
): Record<string, boolean> {
	const sourceKey = agentPinKey(profile, agentId);
	const targetKey = agentPinKey(target.profile, target.agentId);
	if (sourceKey === targetKey) return pinned as Record<string, boolean>;
	if (pinned[targetKey] !== true) {
		return pinned[sourceKey] === true
			? (pinned as Record<string, boolean>)
			: withAgentPinned(pinned, profile, agentId, true);
	}
	const entries = Object.entries(pinned).filter(
		([key, on]) => on === true && key !== sourceKey,
	);
	const targetIndex = entries.findIndex(([key]) => key === targetKey);
	entries.splice(targetIndex + (target.position === "after" ? 1 : 0), 0, [
		sourceKey,
		true,
	]);
	const next = Object.fromEntries(entries);
	if (pinned[sourceKey] === true) {
		const previousOrder = pinnedAgentKeys(pinned);
		const nextOrder = pinnedAgentKeys(next);
		if (
			previousOrder.length === nextOrder.length &&
			previousOrder.every((key, index) => key === nextOrder[index])
		) {
			return pinned as Record<string, boolean>;
		}
	}
	return next;
}

/** Reorders `pinned`'s agent-pin entries in place to follow `orderedAgentKeys`,
 * keeping non-agent pane pins in their original slots and never adding or
 * resurrecting removed keys. Returns `pinned` unchanged when order already matches. */
export function withAgentPinsOrdered(
	pinned: PinnedPanes,
	orderedAgentKeys: readonly string[],
): Record<string, boolean> {
	const currentAgents = pinnedAgentKeys(pinned);
	if (currentAgents.length === 0) return pinned as Record<string, boolean>;
	const agentSet = new Set(currentAgents);
	const placed = new Set<string>();
	const nextAgents: string[] = [];
	for (const key of orderedAgentKeys) {
		if (!agentSet.has(key) || placed.has(key)) continue;
		placed.add(key);
		nextAgents.push(key);
	}
	for (const key of currentAgents) {
		if (!placed.has(key)) nextAgents.push(key);
	}
	if (nextAgents.every((key, index) => key === currentAgents[index])) {
		return pinned as Record<string, boolean>;
	}
	let agentIndex = 0;
	const entries: [string, boolean][] = [];
	for (const [key, on] of Object.entries(pinned)) {
		if (on !== true) continue;
		if (isAgentPinKey(key)) {
			entries.push([nextAgents[agentIndex++], true]);
		} else {
			entries.push([key, true]);
		}
	}
	return Object.fromEntries(entries);
}

/** `pinned` after an agent's record changed: when another backend runs the
 * agent now, its pin is kept under that one, in the place it had. */
export function withAgentPinCarried(pinned: PinnedPanes, before: Agent, after: Agent): Record<string, boolean> {
	const from = agentPinKeyOf(before);
	const to = agentPinKeyOf(after);
	if (from === to || pinned[from] !== true) return pinned;
	return Object.fromEntries(Object.entries(pinned).map(([key, on]) => [key === from ? to : key, on]));
}

/** The key a pane's pin is kept under: its agent's while it shows one of the
 * app's agents, the pane's own otherwise. */
export function pinKeyOfPane(desktopId: string | undefined, paneId: string, agent: Agent | undefined): string {
	return agent ? agentPinKeyOf(agent) : panePinKey(desktopId, paneId);
}

/** `pinned` as the panes read it, for what sorts panes by their own keys:
 * a pane that shows one of the app's agents is pinned when its agent is, and
 * only then. */
export function withAgentPinsOnPanes(
	pinned: PinnedPanes,
	panes: readonly { readonly desktopId: string; readonly key: string; readonly agentId?: string }[],
	agents: readonly Agent[],
): PinnedPanes {
	const keys = new Map(agents.map((agent) => [agent.id, agentPinKeyOf(agent)]));
	let shown: Record<string, boolean> | undefined;
	for (const pane of panes) {
		const key = pane.agentId === undefined ? undefined : keys.get(pane.agentId);
		if (key === undefined) continue;
		const paneKey = panePinKey(pane.desktopId, pane.key);
		const on = pinned[key] === true;
		if ((pinned[paneKey] === true) === on) continue;
		shown ??= { ...pinned };
		if (on) shown[paneKey] = true;
		else delete shown[paneKey];
	}
	return shown ?? pinned;
}

/** The move of a pane's pin to the agent the pane shows: a pin from before
 * agent pins, one an app from before them still makes, and one made on a
 * shell that then became an agent's pane. The pane's own pin goes. The app
 * does it each time it loads what was kept, so it needs no version step. */
export function withAgentPanePinsMoved(
	pinned: PinnedPanes,
	layouts: Readonly<Record<string, unknown>>,
	agents: readonly Agent[],
): Record<string, boolean> {
	const keys = new Map(agents.map((agent) => [agent.id, agentPinKeyOf(agent)]));
	let moved: Record<string, boolean> | undefined;
	for (const [desktopId, layout] of Object.entries(layouts)) {
		for (const pane of panelsFromLayout(layout)) {
			const paneKey = panePinKey(desktopId, pane.id);
			if (pinned[paneKey] !== true) continue;
			const agentId = agentIdFromPane(pane);
			const key = agentId === undefined ? undefined : keys.get(agentId);
			if (key === undefined) continue;
			moved ??= { ...pinned };
			delete moved[paneKey];
			moved[key] = true;
		}
	}
	return moved ?? pinned;
}

/** `pinned` without the pins of agents that were removed. */
export function withoutPinsOfAgents(pinned: PinnedPanes, removed: ReadonlySet<string>): Record<string, boolean> {
	const gone = Object.keys(pinned).filter((key) => {
		const agent = pinnedAgentOf(key);
		return agent !== undefined && removed.has(agent.agentId);
	});
	if (gone.length === 0) return pinned;
	const rest = { ...pinned };
	for (const key of gone) delete rest[key];
	return rest;
}
