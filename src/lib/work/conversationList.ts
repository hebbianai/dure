// The new Work screen's one list (#2651): one row per conversation with an
// agent, in the order the person works through them.
import { compareRecentActivity } from "@/lib/agents/agentIdle";
import { waitsForPerson } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";

/** What the list needs of one of the app's agents. */
export interface ListAgent {
	id: string;
	/** The backend that runs it, as a direct conversation's source names it. */
	profile: string;
	/** It has a manager. */
	managed: boolean;
	/** It has agents under it. */
	leads: boolean;
	/** A question or an approval in its own dialog that only the person can
	 * answer. */
	needsPerson: boolean;
	/** Its session goes on, this app can't reach it (which proves no end),
	 * or it ended. */
	session: "live" | "unreached" | "ended";
	/** When it was last active, the time its rows show; absent when nobody
	 * saw it. */
	activityAt?: number;
}

/** What the list needs of a conversation with the person: the desktop's
 * `DirectConversation`, or the phone's conversation of a computer. */
export interface ListDirect extends TeamRecentConversation {
	/** Names it among all backends'. */
	key: string;
	/** The backend that keeps it. */
	source: { profile: string };
}

/** One row: an agent, its conversation with the person, or both. */
export interface WorkConversationRow<A extends ListAgent = ListAgent, D extends ListDirect = ListDirect> {
	key: string;
	agent?: A;
	direct?: D;
	/** Something waits for the person: words not read yet, a question still
	 * open, or a question or approval in the agent's own dialog. */
	waits: boolean;
	/** When its newest word came. */
	atMs?: number;
}

export interface WorkConversationList<A extends ListAgent = ListAgent, D extends ListDirect = ListDirect> {
	rows: readonly WorkConversationRow<A, D>[];
	/** How many of `rows` show before "Show all". */
	shown: number;
}

/** How many rows that don't wait show before "Show all". */
export const RESTING_SHOWN = 8;

/** An agent among all backends': two may have the same id. */
function agentKey(profile: string, agentId: string): string {
	return `${profile}\n${agentId}`;
}

/** The agent a direct conversation is with, by its id on the
 * conversation's backend. */
function partyAgentId(direct: ListDirect): string | undefined {
	return direct.with.find((party) => party.kind === "agent" && party.agentId)?.agentId;
}

/** Every agent whose session didn't end that has no manager or leads
 * agents of its own, and any agent, on this computer or a server, that spoke
 * to the person or waits for them. A conversation whose agent this app
 * doesn't list stays in the list. In `compareRows`' order. */
export function workConversationList<A extends ListAgent, D extends ListDirect>(
	agents: readonly A[],
	directs: readonly D[],
): WorkConversationList<A, D> {
	const byAgent = new Map<string, D>();
	const unmatched: D[] = [];
	const known = new Set(agents.map((agent) => agentKey(agent.profile, agent.id)));
	for (const direct of directs) {
		const agentId = partyAgentId(direct);
		const key = agentId === undefined ? undefined : agentKey(direct.source.profile, agentId);
		if (key !== undefined && known.has(key) && !byAgent.has(key)) byAgent.set(key, direct);
		else unmatched.push(direct);
	}
	const rows: WorkConversationRow<A, D>[] = [];
	for (const agent of agents) {
		const direct = byAgent.get(agentKey(agent.profile, agent.id));
		const listed = (!agent.managed || agent.leads) && agent.session !== "ended";
		if (!listed && !direct && !agent.needsPerson) continue;
		rows.push(row(agentKey(agent.profile, agent.id), agent, direct));
	}
	// The same key as when the app lists its agent: a row stays the one
	// chosen when the agent comes or goes.
	for (const direct of unmatched) {
		const agentId = partyAgentId(direct);
		rows.push(row<A, D>(agentId === undefined ? direct.key : agentKey(direct.source.profile, agentId), undefined, direct));
	}
	rows.sort(compareRows);
	const waiting = rows.filter((each) => each.waits).length;
	return { rows, shown: Math.min(rows.length, waiting + RESTING_SHOWN) };
}

/** What waits comes first, then the newest words. Among those that said
 * nothing yet: a session that goes on before one this app can't reach, then
 * agents that lead others, then the one active last. The sort is stable, so
 * the rest keep the order the agents started in. */
function compareRows(a: WorkConversationRow<ListAgent, ListDirect>, b: WorkConversationRow<ListAgent, ListDirect>): number {
	return (
		Number(b.waits) - Number(a.waits) ||
		Number(a.atMs === undefined) - Number(b.atMs === undefined) ||
		(b.atMs ?? 0) - (a.atMs ?? 0) ||
		Number(b.agent?.session === "live") - Number(a.agent?.session === "live") ||
		Number(b.agent?.leads === true) - Number(a.agent?.leads === true) ||
		compareRecentActivity(a.agent ?? {}, b.agent ?? {})
	);
}

function row<A extends ListAgent, D extends ListDirect>(
	key: string,
	agent: A | undefined,
	direct: D | undefined,
): WorkConversationRow<A, D> {
	const waits = agent?.needsPerson === true || (direct !== undefined && waitsForPerson(direct));
	const atMs = direct?.newest.atMs;
	return {
		key,
		...(agent ? { agent } : {}),
		...(direct ? { direct } : {}),
		waits,
		...(atMs === undefined ? {} : { atMs }),
	};
}
