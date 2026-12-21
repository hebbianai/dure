// The new Work screen's one list (#2651): one row per conversation with an
// agent, in the order the person works through them.
import { compareRecentActivity } from "@/lib/agents/agentIdle";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { agentManagerCandidateDetails } from "@/lib/agents/relations/agentManagerOptions";
import { matchesSpacesQuery, normalizeSpacesQuery } from "@/lib/spaces/spacesSearch";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { waitsForPerson } from "@/lib/team/recentConversations";
import type { WorkOpening } from "@/lib/work/workConversationStore";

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

/** One row: an agent, its conversation with the person, or both. */
export interface WorkConversationRow<A extends ListAgent = ListAgent> {
	key: string;
	agent?: A;
	direct?: DirectConversation;
	/** Something waits for the person: words not read yet, a question still
	 * open, or a question or approval in the agent's own dialog. */
	waits: boolean;
	/** When its newest word came. */
	atMs?: number;
}

export interface WorkConversationList<A extends ListAgent = ListAgent> {
	rows: readonly WorkConversationRow<A>[];
	/** How many of `rows` show before "Show all". */
	shown: number;
	/** `rows`, and the agents the list leaves out: managed ones that said
	 * nothing and ended ones. Search finds among these, and the one that
	 * shows is one of them. In the same order. */
	every: readonly WorkConversationRow<A>[];
}

/** How many rows that don't wait show before "Show all". */
export const RESTING_SHOWN = 8;

/** An agent among all backends': two may have the same id. */
export function agentKey(profile: string, agentId: string): string {
	return `${profile}\n${agentId}`;
}

/** The agent a direct conversation is with, by its id on the
 * conversation's backend. */
export function partyAgentId(direct: DirectConversation): string | undefined {
	return direct.with.find((party) => party.kind === "agent" && party.agentId)?.agentId;
}

/** Every agent whose session didn't end that has no manager or leads
 * agents of its own, and any agent, on this computer or a server, that spoke
 * to the person or waits for them. A conversation whose agent this app
 * doesn't list stays in the list. In `compareRows`' order. */
export function workConversationList<A extends ListAgent>(
	agents: readonly A[],
	directs: readonly DirectConversation[],
): WorkConversationList<A> {
	const byAgent = new Map<string, DirectConversation>();
	const unmatched: DirectConversation[] = [];
	const known = new Set(agents.map((agent) => agentKey(agent.profile, agent.id)));
	for (const direct of directs) {
		const agentId = partyAgentId(direct);
		const key = agentId === undefined ? undefined : agentKey(direct.source.profile, agentId);
		if (key !== undefined && known.has(key) && !byAgent.has(key)) byAgent.set(key, direct);
		else unmatched.push(direct);
	}
	const rows: WorkConversationRow<A>[] = [];
	const leftOut: WorkConversationRow<A>[] = [];
	for (const agent of agents) {
		const direct = byAgent.get(agentKey(agent.profile, agent.id));
		const listed = (!agent.managed || agent.leads) && agent.session !== "ended";
		const into = listed || direct || agent.needsPerson ? rows : leftOut;
		into.push(row(agentKey(agent.profile, agent.id), agent, direct));
	}
	// The same key as when the app lists its agent: a row stays the one
	// chosen when the agent comes or goes.
	for (const direct of unmatched) {
		const agentId = partyAgentId(direct);
		rows.push(row<A>(agentId === undefined ? direct.key : agentKey(direct.source.profile, agentId), undefined, direct));
	}
	rows.sort(compareRows);
	const waiting = rows.filter((each) => each.waits).length;
	return {
		rows,
		shown: Math.min(rows.length, waiting + RESTING_SHOWN),
		every: leftOut.length === 0 ? rows : [...rows, ...leftOut].sort(compareRows),
	};
}

/** What the app shows of a row's agent, for search to read. */
export interface RowAgentWords {
	name?: string;
	project?: string;
}

/** The rows that hold `query`, in their order: in the agent's name or
 * project, the name its conversation gives it, or the newest words said.
 * It matches as Spaces search does (`spacesSearch.ts`). Nothing to search
 * for finds every row. */
export function findWorkConversations<A extends ListAgent>(
	every: readonly WorkConversationRow<A>[],
	query: string,
	wordsOf: (row: WorkConversationRow<A>) => RowAgentWords,
): readonly WorkConversationRow<A>[] {
	const normalized = normalizeSpacesQuery(query);
	if (!normalized) return every;
	return every.filter((each) => {
		const { name, project } = wordsOf(each);
		const party = each.direct?.with.find((one) => one.kind === "agent");
		return matchesSpacesQuery(normalized, [name, project, party?.name, each.direct?.newest.text]);
	});
}

/** What a row's mark carries on its corner: its session's state, and orange
 * while the row waits for the person. Words not read yet and a question
 * still open wait too, and no session state knows them. A session that
 * asks for the person itself, or failed, keeps its own sign and name. */
export function rowMarkState(
	waits: boolean,
	session: AgentDisplayState | undefined,
): AgentDisplayState | undefined {
	const tone = session && AGENT_STATUS_MARK[session].tone;
	return !waits || tone === "attention" || tone === "danger" ? session : "input";
}

/** What waits comes first, then the newest words. Among those that said
 * nothing yet: a session that goes on before one this app can't reach, then
 * agents that lead others, then the one active last. The sort is stable, so
 * the rest keep the order the agents started in. */
function compareRows(a: WorkConversationRow, b: WorkConversationRow): number {
	return (
		Number(b.waits) - Number(a.waits) ||
		Number(a.atMs === undefined) - Number(b.atMs === undefined) ||
		(b.atMs ?? 0) - (a.atMs ?? 0) ||
		Number(b.agent?.session === "live") - Number(a.agent?.session === "live") ||
		Number(b.agent?.leads === true) - Number(a.agent?.leads === true) ||
		compareRecentActivity(a.agent ?? {}, b.agent ?? {})
	);
}

function row<A extends ListAgent>(
	key: string,
	agent: A | undefined,
	direct: DirectConversation | undefined,
): WorkConversationRow<A> {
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

/** What the screen shows of the list. */
export interface ShownWorkRow<R extends WorkConversationRow> {
	row?: R;
	/** A conversation asked for is not in the list yet and may still come,
	 * so nothing is chosen in its place meanwhile. */
	waiting: boolean;
}

/** The row the screen shows: a conversation asked for by place (a click on
 * an agent's alert, #3105) once the list has it, and none while it doesn't
 * and may still come: a backend is still `reading`, or it was asked just
 * now (`fresh`). Otherwise the row chosen, also one the list leaves out
 * (search finds those), or the list's first. `organizationOf` names the
 * workspace a backend keeps its conversations in. */
export function shownWorkRow<R extends WorkConversationRow>(
	{ rows, every }: { readonly rows: readonly R[]; readonly every: readonly R[] },
	{
		chosen,
		opening,
		organizationOf,
		reading,
	}: {
		chosen: string | null;
		opening: WorkOpening | null;
		organizationOf: (profile: string) => string | undefined;
		reading: boolean;
	},
): ShownWorkRow<R> {
	if (opening) {
		const asked = every.find(
			({ direct }) =>
				direct !== undefined &&
				direct.conversation === opening.conversation &&
				organizationOf(direct.source.profile) === opening.organization,
		);
		if (asked) return { row: asked, waiting: false };
		if (reading || opening.fresh) return { waiting: true };
	}
	const row = every.find((each) => each.key === chosen) ?? rows[0];
	return { ...(row ? { row } : {}), waiting: false };
}

/** A row as told apart from the others. */
export interface WorkRowPlace {
	key: string;
	name: string;
	/** What the person calls the computer it runs on. */
	computer: string;
	/** Where one of the app's agents works: its launch slug, branch and
	 * checkout. */
	agent?: { name: string; branch: string; worktreePath: string };
}

/** What each row says after its name, by row key, so that no two rows read
 * the same where something tells them apart: the computer, only where
 * another row of the same name runs on another computer; then, among those
 * that still read alike, where the agent works, as the manager menu tells
 * candidates of one title apart (agentManagerCandidateDetails). A row that
 * needs nothing more has no entry. */
export function workRowDetails(
	rows: readonly WorkRowPlace[],
): ReadonlyMap<string, readonly string[]> {
	const details = new Map<string, string[]>();
	for (const group of groupsOf(rows, (row) => row.name)) {
		if (new Set(group.map((row) => row.computer)).size < 2) continue;
		for (const row of group) details.set(row.key, [row.computer]);
	}
	const reads = (row: WorkRowPlace) => JSON.stringify([row.name, ...(details.get(row.key) ?? [])]);
	for (const group of groupsOf(rows, reads)) {
		const where = agentManagerCandidateDetails(
			group.flatMap(({ key, agent }) =>
				agent
					? [{ id: key, title: "", name: agent.name, branch: agent.branch, worktreePath: agent.worktreePath }]
					: [],
			),
		);
		for (const [key, detail] of where) {
			if (detail.kind === "where") details.set(key, [...(details.get(key) ?? []), detail.text]);
		}
	}
	return details;
}

/** The groups of two or more rows that `by` names alike, in list order. */
function groupsOf(rows: readonly WorkRowPlace[], by: (row: WorkRowPlace) => string): WorkRowPlace[][] {
	const groups = new Map<string, WorkRowPlace[]>();
	for (const row of rows) {
		const key = by(row);
		const group = groups.get(key);
		if (group) group.push(row);
		else groups.set(key, [row]);
	}
	return [...groups.values()].filter((group) => group.length > 1);
}
