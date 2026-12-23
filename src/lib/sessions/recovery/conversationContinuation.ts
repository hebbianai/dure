import type { hasPositiveAgentRuntimeObservation } from "@/lib/agents/agentRuntimeLiveness";
import { cutName, MAX_AGENT_DISPLAY_NAME_LENGTH } from "@/lib/agents/agentDisplayName";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import {
	conversationRegistrationPeers,
	runningConversationPeers,
} from "@/lib/sessions/recovery/conversationRegistrationPeers";
import type {
	ContinuedConversationsByEndedAgent,
	ConversationNameMove,
} from "@/lib/sessions/recovery/continuedConversations";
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
	const kept = cutName(title, MAX_AGENT_DISPLAY_NAME_LENGTH - suffix.length);
	return kept.trimEnd() + suffix;
}

/** The Agent that went on after an ended one, past those that are gone. */
function listedSuccessor(
	agents: readonly Agent[],
	endedId: string,
	continued: ContinuedConversationsByEndedAgent,
): string | undefined {
	const seen = new Set([endedId]);
	let next = continued[endedId]?.nextAgentId;
	while (next !== undefined && !seen.has(next)) {
		if (agents.some(({ id }) => id === next)) return next;
		seen.add(next);
		next = continued[next]?.nextAgentId;
	}
	return undefined;
}

/** The name the conversation goes by, and the ended Agent that still has it:
 * the last one nobody went on after yet. Earlier ones passed theirs on when
 * they ended. If every Agent it went to is gone, the one before them has it
 * again, unless a person called that record something else since. */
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
		if (listedSuccessor(agents, source.id, continued)) continue;
		const { passedOn } = record;
		if (!passedOn) return { source, title };
		if (title === passedOn.leftAs) return { source, title: passedOn.title };
	}
	return undefined;
}

/** Whether `own` is what `record` says its Agent was left with. One the
 * first version wrote does not say: there it is `title` with a number. */
function wasLeftAs(
	own: string,
	title: string,
	record: ContinuedConversationsByEndedAgent[string] | undefined,
): boolean {
	if (!record) return false;
	if (record.passedOn) return own === record.passedOn.leftAs;
	const number = / \((\d+)\)$/.exec(own)?.[1];
	return number !== undefined && own === earlierName(title, Number(number));
}

/** Whether Dure left this Agent's record with the name it shows, "name (1)",
 * when its conversation went on in another one. What a person called the
 * record since is theirs. */
export function leftByContinuation(
	agents: readonly Agent[],
	agent: Agent,
	continued: ContinuedConversationsByEndedAgent,
): boolean {
	const own = agent.displayName?.trim();
	const record = continued[agent.id];
	if (!own || !record) return false;
	if (record.passedOn) return own === record.passedOn.leftAs;
	return agents.some((other) => {
		const title = other.id === agent.id ? undefined : chosenAgentTitle(other);
		return title !== undefined && wasLeftAs(own, title, record);
	});
}

/** Which name moves to `continuingId`, if any. A conversation keeps the name a
 * person gave it, whatever the Agent that continues it was started as
 * (`claude-1`), and the ended record is left with the next free "name (1)", so
 * two Agents never show the same one. `continued` are the continuations
 * already acted on: a name moves once, so what a person calls the Agent
 * afterwards stays. */
export function conversationNameMove(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
	continued: ContinuedConversationsByEndedAgent,
): ConversationNameMove | undefined {
	const continuing = agents.find(({ id }) => id === continuingId);
	const move = nameToMove(agents, endedIds, continuingId, continued);
	if (!continuing || !move) return undefined;
	const { source, title } = move;
	// A name a person gave the continuing Agent is its own. What it was left
	// with when it ended before gives way (A, B, then A again).
	const own = continuing.displayName?.trim();
	if (own && own !== title && !wasLeftAs(own, title, continued[continuingId])) {
		return undefined;
	}
	const taken = new Set(
		agents
			.filter(({ id }) => id !== continuingId && id !== source.id)
			.map(chosenAgentTitle),
	);
	let number = 1;
	while (taken.has(earlierName(title, number))) number += 1;
	return {
		fromAgentId: source.id,
		toAgentId: continuingId,
		title,
		leftAs: earlierName(title, number),
	};
}

export function withConversationNameMoved(
	agents: readonly Agent[],
	{ fromAgentId, toAgentId, title, leftAs }: ConversationNameMove,
): readonly Agent[] {
	// A title quick dispatch made up stays one on the Agent it moves to.
	const suggested = agents.find(({ id }) => id === fromAgentId)?.suggestedName;
	return agents.map((agent) => {
		if (agent.id === fromAgentId) return { ...agent, displayName: leftAs };
		if (agent.id !== toAgentId) return agent;
		return title === agent.name
			? // Its own Run name is the one the person gave.
				{ ...agent, displayName: undefined, nameSupplied: true }
			: {
					...agent,
					displayName: title,
					...(suggested === title ? { suggestedName: title } : {}),
				};
	});
}

/** `agents` where the one that continues is shown as the last ended one was:
 * as its conversation, or its terminal. What a person left unsent is then in
 * view. Their own choice on the continuing Agent stays. */
export function withViewCarried(
	agents: readonly Agent[],
	endedIds: ReadonlySet<string>,
	continuingId: string,
	continued: ContinuedConversationsByEndedAgent,
): readonly Agent[] {
	const ended = [...agents]
		.reverse()
		.find(({ id }) => endedIds.has(id) && id !== continuingId && !continued[id]);
	const view = ended?.nativeView;
	const continuing = agents.find(({ id }) => id === continuingId);
	if (!view || !continuing || continuing.nativeView) return agents;
	return agents.map((agent) =>
		agent === continuing ? { ...agent, nativeView: view } : agent,
	);
}
