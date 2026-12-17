import type { hasPositiveAgentRuntimeObservation } from "@/lib/agents/agentRuntimeLiveness";
import { normalizeAgentDisplayName } from "@/lib/agents/agentDisplayName";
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

const earlierName = (title: string, number: number) => `${title} (${number})`;

/** Whether `title` is what an earlier record of the Agent titled `current`
 * was left with. */
function isEarlierName(title: string, current: string | undefined): boolean {
	return (
		current !== undefined &&
		title.startsWith(`${current} (`) &&
		/^\d+\)$/.test(title.slice(current.length + 2))
	);
}

/** A conversation keeps the name a person gave it, whatever the Agent that
 * continues it was started as (`claude-1`). `agents` with that name moved from
 * the newest ended Agent of the conversation to `continuingId`, and the ended
 * one left with the next free "name (1)", so two Agents never show the same
 * one. A title the continuing Agent was given since stays. Returns `agents`
 * itself when nothing moves. */
export function withConversationNameMoved(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
): readonly Agent[] {
	const continuing = agents.find((agent) => agent.id === continuingId);
	if (!continuing || continuing.displayName?.trim()) return agents;
	// Agents are listed oldest first, so the newest ended one comes first here.
	const given = agents
		.filter((agent) => endedIds.has(agent.id) || agent === continuing)
		.map((agent) => ({ agent, title: chosenAgentTitle(agent) }))
		.reverse();
	const source = given.find(
		({ agent, title }) =>
			agent !== continuing &&
			title !== undefined &&
			// An earlier record's name is not the conversation's.
			!given.some((other) => isEarlierName(title, other.title)),
	);
	if (!source?.title) return agents;
	const { title } = source;
	const taken = new Set(agents.map(chosenAgentTitle));
	let number = 1;
	while (taken.has(earlierName(title, number))) number += 1;
	return agents.map((agent) =>
		agent === continuing
			? {
					...agent,
					displayName: normalizeAgentDisplayName(agent.name, title),
				}
			: agent === source.agent
				? { ...agent, displayName: earlierName(title, number) }
				: agent,
	);
}
