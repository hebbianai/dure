import type { hasPositiveAgentRuntimeObservation } from "@/lib/agents/agentRuntimeLiveness";
import { MAX_AGENT_DISPLAY_NAME_LENGTH } from "@/lib/agents/agentDisplayName";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	conversationRegistrationPeers,
	runningConversationPeers,
} from "@/lib/sessions/recovery/conversationRegistrationPeers";
import { chosenAgentTitle } from "@/lib/workspace/pane/paneTitle";
import type { Agent } from "@/types";

type AgentObservations = Omit<
	Parameters<typeof hasPositiveAgentRuntimeObservation>[0],
	"agent"
> & { readonly agents: readonly Agent[] };

const NOBODY: readonly Agent[] = [];

/** The running Agents that go on with the conversation of an Agent whose own
 * session has ended, on the same backend and for the same provider. An Agent
 * that only lost its connection has not ended. The account may differ: moving
 * a conversation to another account is how most of them continue (#2385). */
export function continuingAgents(
	state: AgentObservations,
	agentId: string,
): readonly Agent[] {
	if (state.agentActivity[agentId] !== "exited") return NOBODY;
	return runningConversationPeers(
		conversationRegistrationPeers(state.agents, agentId),
		state,
	);
}

/** Agents by the conversation they record, for conversations more than one
 * Agent records. Nearly every conversation has one Agent, so what reads this
 * on each change has next to nothing to compare. */
export function sharedConversations(
	agents: readonly Agent[],
): readonly (readonly Agent[])[] {
	const byConversation = new Map<string, Agent[]>();
	for (const agent of agents) {
		const conversationId = managedConversationId(agent);
		if (!conversationId) continue;
		const sharing = byConversation.get(conversationId);
		if (sharing) sharing.push(agent);
		else byConversation.set(conversationId, [agent]);
	}
	return [...byConversation.values()].filter((sharing) => sharing.length > 1);
}

/** The title an ended record is left with: "name (1)". A long name gives way
 * to its number, which is what tells the two apart. */
function earlierName(title: string, number: number): string {
	const suffix = ` (${number})`;
	return title.slice(0, MAX_AGENT_DISPLAY_NAME_LENGTH - suffix.length) + suffix;
}

/** The ended Agent whose name is the conversation's: the one nobody went on
 * after yet. Earlier ones passed theirs on when they ended. */
function lastToHoldTheName(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
	nextAgentIds: Readonly<Record<string, string>>,
): Agent | undefined {
	return agents
		.filter(({ id }) => {
			const next = nextAgentIds[id];
			return (
				endedIds.has(id) &&
				id !== continuingId &&
				(next === undefined || !endedIds.has(next)) &&
				next !== continuingId
			);
		})
		.reverse()
		.find((agent) => chosenAgentTitle(agent) !== undefined);
}

/** A conversation keeps the name a person gave it, whatever the Agent that
 * continues it was started as (`claude-1`). `agents` with that name moved from
 * the last ended Agent of the conversation to `continuingId`, and the ended
 * one left with the next free "name (1)", so two Agents never show the same
 * one. `nextAgentIds` are the continuations already acted on: a name moves
 * once, so what a person calls the Agent afterwards stays. Returns `agents`
 * itself when nothing moves. */
export function withConversationNameMoved(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
	nextAgentIds: Readonly<Record<string, string>>,
): readonly Agent[] {
	const continuing = agents.find(({ id }) => id === continuingId);
	const source = lastToHoldTheName(agents, endedIds, continuingId, nextAgentIds);
	const title = source && chosenAgentTitle(source);
	if (!continuing || !title) return agents;
	// A name the continuing Agent was given since is its own, unless it only
	// has the number it was left with when it ended before (A, B, then A).
	const wentBack = nextAgentIds[continuingId] !== undefined;
	if (continuing.displayName?.trim() && !wentBack) return agents;
	const taken = new Set(
		agents.filter(({ id }) => id !== continuingId).map(chosenAgentTitle),
	);
	let number = 1;
	while (taken.has(earlierName(title, number))) number += 1;
	return agents.map((agent) => {
		if (agent === source) {
			return { ...agent, displayName: earlierName(title, number) };
		}
		if (agent !== continuing) return agent;
		return title === agent.name
			? // Its own Run name is the one the person gave.
				{ ...agent, displayName: undefined, nameSupplied: true }
			: { ...agent, displayName: title };
	});
}
