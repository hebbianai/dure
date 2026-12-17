import type { hasPositiveAgentRuntimeObservation } from "@/lib/agents/agentRuntimeLiveness";
import { MAX_AGENT_DISPLAY_NAME_LENGTH } from "@/lib/agents/agentDisplayName";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	conversationRegistrationPeers,
	runningConversationPeers,
} from "@/lib/sessions/recovery/conversationRegistrationPeers";
import type { ContinuedConversationsByEndedAgent } from "@/lib/sessions/recovery/continuedConversations";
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

/** Whether `shown` is what an Agent that was called `title` was left with. */
function isEarlierName(shown: string, title: string): boolean {
	const number = / \((\d+)\)$/.exec(shown)?.[1];
	return number !== undefined && earlierName(title, Number(number)) === shown;
}

/** `title` without the number an ended record was left with. */
const withoutNumber = (title: string) => title.replace(/ \(\d+\)$/, "");

/** The name the conversation goes by, and the ended Agent that still has it:
 * the last one nobody went on after yet. Earlier ones passed theirs on when
 * they ended. If the Agent it went to is gone, the one before it kept the name
 * with a number. */
function nameToMove(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
	continued: ContinuedConversationsByEndedAgent,
): { readonly source: Agent; readonly title: string } | undefined {
	for (const source of [...agents].reverse()) {
		if (!endedIds.has(source.id) || source.id === continuingId) continue;
		const title = chosenAgentTitle(source);
		if (title === undefined) continue;
		const record = continued[source.id];
		// A name that was still awaited is the Run's own. One the app shows
		// instead was left here by the move, or is what a person calls the
		// record now.
		const arrived =
			record?.nameAwaited === true &&
			record.nextAgentId === continuingId &&
			!source.displayName?.trim();
		if (!record || arrived) return { source, title };
		if (!agents.some(({ id }) => id === record.nextAgentId)) {
			return { source, title: withoutNumber(title) };
		}
	}
	return undefined;
}

/** A conversation keeps the name a person gave it, whatever the Agent that
 * continues it was started as (`claude-1`). `agents` with that name moved from
 * the last ended Agent of the conversation to `continuingId`, and the ended
 * one left with the next free "name (1)", so two Agents never show the same
 * one. `continued` are the continuations already acted on: a name moves once,
 * so what a person calls the Agent afterwards stays. Returns `agents` itself
 * when nothing moves. */
export function withConversationNameMoved(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
	continued: ContinuedConversationsByEndedAgent,
): readonly Agent[] {
	const continuing = agents.find(({ id }) => id === continuingId);
	const move = nameToMove(agents, endedIds, continuingId, continued);
	if (!continuing || !move) return agents;
	const { source, title } = move;
	// A name a person gave the continuing Agent is its own. Only the number it
	// was left with when it ended before gives way (A, B, then A again).
	const own = continuing.displayName?.trim();
	const wentBack =
		continued[continuingId] !== undefined &&
		own !== undefined &&
		isEarlierName(own, title);
	if (own && own !== title && !wentBack) return agents;
	const taken = new Set(
		agents
			.filter(({ id }) => id !== continuingId && id !== source.id)
			.map(chosenAgentTitle),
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
