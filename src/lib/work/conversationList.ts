// The new Work screen's one list (#2651): one row per conversation with an
// agent, in the order the person works through them.
import { compareRecentActivity } from "@/lib/agents/agentIdle";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { agentManagerCandidateDetails } from "@/lib/agents/relations/agentManagerOptions";
import { pathBasename } from "@/lib/files/paths";
import { matchesSpacesQuery, normalizeSpacesQuery } from "@/lib/spaces/spacesSearch";
import { liveDirectAgentId, readerMessageUnconfirmed, recentAgent, waitsForPerson } from "@/lib/team/recentConversations";
import type { TeamParty, TeamRecentConversation } from "@/lib/team/teamModel";
import { daysBefore, formatMomentIn, momentLabelIn } from "@/lib/ui/clockMoment";
import type { WorkOpening } from "@/lib/work/workConversationStore";
import { type Agent, type Provider, PROVIDERS } from "@/types";

/** What the list needs of one of the app's agents. */
export interface ListAgent {
	id: string;
	/** The backend that runs it, as a direct conversation's source names it. */
	profile: string;
	/** The person pinned it: its place among the pinned ones, from 0. */
	pinned?: number;
	/** It has a manager. */
	managed: boolean;
	/** The row (`agentKey`) of the agent that manages it. That one may run on
	 * another backend: a server's worker under this computer's lead. */
	lead?: string;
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
	/** Since when its backend has it at rest (#3928); absent while it runs. */
	restingSince?: number;
	/** When it was made; absent on agents recorded before that was kept. */
	startedAt?: number;
}

/** What the list needs of a conversation with the person: the desktop's
 * `DirectConversation`, or the phone's conversation of a computer. */
export interface ListDirect extends TeamRecentConversation {
	/** Names it among all backends'. */
	key: string;
	/** The backend that keeps it. */
	source: { profile: string };
	/** Words the person sent that did not go out; the desktop keeps these. */
	notSent?: boolean;
}

/** One row: an agent, its conversation with the person, or both. */
export interface WorkConversationRow<A extends ListAgent = ListAgent, D extends ListDirect = ListDirect> {
	key: string;
	agent?: A;
	direct?: D;
	/** Something waits for the person: words not read yet, a question still
	 * open, a question or approval in the agent's own dialog, or a message
	 * of theirs of which nobody knows whether the agent has it (#4301),
	 * unless that agent is stopped (`unconfirmedWaits`). */
	waits: boolean;
	/** Unread in linked channels, separate from the agent's own questions. */
	teammateQuestions?: number;
	/** Its agent has not started: the person's message waits for another try
	 * (#3532), or the start for their answer about its folder (#3460). Never
	 * one whose folder they declined (`folderDeclined`). */
	startWaits?: boolean;
	/** An unlisted chat agent whose backend activity reports an approval,
	 * question, sign-in, or error that only the person can resolve. */
	unlistedNeedsPerson?: true;
	/** A child that needs a sign-in or folder answer before it can run. */
	child?: { agentId: string; name: string; profile: string; lead?: string };
	/** When its newest word came. */
	atMs?: number;
}

export interface WorkConversationList<A extends ListAgent = ListAgent, D extends ListDirect = ListDirect> {
	rows: readonly WorkConversationRow<A, D>[];
	/** `rows`, and the agents the list leaves out: ended ones that said
	 * nothing. Search finds among these, and the one that shows is one of
	 * them. In the same order. */
	every: readonly WorkConversationRow<A, D>[];
}

/** How many rows of one group show before "Show all". */
export const RESTING_SHOWN = 8;

/** Work names an agent by the app's title, then the conversation's name,
 * then its backend id if no name was kept. */
export function workAgentName(party: Pick<TeamParty, "name" | "agentId"> | undefined, title?: string): string {
	return title ?? (party?.name?.trim() ? party.name : party?.agentId ?? "");
}

export function workRowName(row: WorkConversationRow | undefined, title: string | undefined): string {
	return workAgentName(row?.direct ? recentAgent(row.direct) : row?.child, title);
}

/** What a row's agent runs on: the app's own record says it, else its
 * backend, where the app lists no such agent (#3622). */
export function workRowProvider(row: {
	readonly agent?: { readonly app: { readonly provider: Provider } };
	readonly direct?: ListDirect;
}): Provider | undefined {
	return row.agent?.app.provider ?? (row.direct && recentAgent(row.direct)?.provider);
}

/** An agent among all backends': two may have the same id. */
export function agentKey(profile: string, agentId: string): string {
	return `${profile}\n${agentId}`;
}

/** The agent a direct conversation is with, by its id on the
 * conversation's backend. */
export function partyAgentId(direct: ListDirect): string | undefined {
	return direct.with.find((party) => party.kind === "agent" && party.agentId)?.agentId;
}

/** The person's conversation with the agent `agentId` of the backend
 * `profile`: the newest, as its row shows it. */
export function directOfAgent<D extends ListDirect>(
	directs: readonly D[],
	profile: string,
	agentId: string,
): D | undefined {
	return directs.find((direct) => direct.source.profile === profile && partyAgentId(direct) === agentId);
}

/** The person didn't trust the folder of the conversation's agent, which ended
 * its start: they decided it themselves, so nothing waits for them (#4391). */
export function folderDeclined(direct: ListDirect | undefined): boolean {
	return direct?.failedStart?.stage === "folder_not_trusted";
}

/** Every agent whose session didn't end: the person can talk to it. Nothing
 * else decides, not who started it, its folder or whether it spoke yet. A
 * pinned agent stays even after its session ends, as does one with words
 * for the person or a question waiting for them. A
 * conversation whose agent this app doesn't list stays in the list. In
 * `compareRows`' order. */
export function workConversationList<A extends ListAgent, D extends ListDirect>(
	agents: readonly A[],
	directs: readonly D[],
	startedKey?: string,
	/** The rows whose agent never started and whose message waits, by key. */
	failedStarts?: ReadonlyMap<string, { child?: WorkConversationRow["child"]; sinceMs: number }>,
	/** The starts the desktop read itself, by row key. The phone's
	 * conversations name theirs (`failedStart`); this names a declined one. */
	starts?: ReadonlyMap<string, { readonly folderDeclined?: true; readonly startFailedAtMs?: number }>,
	/** Unlisted direct conversations whose backend chat activity waits on a person, by row key. */
	unlistedWaits?: ReadonlySet<string>,
	teammateQuestions?: ReadonlyMap<string, number>,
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
	const leftOut: WorkConversationRow<A, D>[] = [];
	for (const agent of agents) {
		const direct = byAgent.get(agentKey(agent.profile, agent.id));
		const into =
			agent.pinned !== undefined || agent.session !== "ended" || direct || agent.needsPerson ? rows : leftOut;
		into.push(row(agentKey(agent.profile, agent.id), agent, direct));
	}
	// The same key as when the app lists its agent: a row stays the one
	// chosen when the agent comes or goes.
	for (const direct of unmatched) {
		const agentId = partyAgentId(direct);
		const key = agentId === undefined ? direct.key : agentKey(direct.source.profile, agentId);
		const { folderDeclined: declined, startFailedAtMs } = starts?.get(key) ?? {};
		const named: D = declined && startFailedAtMs !== undefined
			? { ...direct, failedStart: { stage: "folder_not_trusted", startFailedAtMs } }
			: direct;
		rows.push(
			row<A, D>(
				key,
				undefined,
				named,
				failedStarts?.has(key) && !folderDeclined(named),
				unlistedWaits?.has(key) === true,
			),
		);
		known.add(key);
	}
	for (const [key, { child, sinceMs }] of failedStarts ?? []) {
		if (child && !known.has(key)) rows.push({ key, child, startWaits: true, waits: true, atMs: sinceMs });
	}
	if (teammateQuestions) {
		for (const row of rows) {
			const count = teammateQuestions.get(row.key);
			if (!count || !row.direct || !liveDirectAgentId(row.direct)) continue;
			row.teammateQuestions = count;
			row.waits = true;
		}
	}
	rows.sort((a, b) => compareRows(a, b, startedKey));
	return {
		rows,
		every: leftOut.length === 0 ? rows : [...rows, ...leftOut].sort((a, b) => compareRows(a, b, startedKey)),
	};
}

/** The row shows both kinds together. Only the agent's own questions
 * belong in the direct conversation's picker. */
export function rowQuestions(row: WorkConversationRow): number {
	return (row.direct?.asking ?? 0) + (row.teammateQuestions ?? 0);
}

/** What the app shows of a row's agent, for search to read. */
export interface RowAgentWords {
	name?: string;
	agent?: Pick<Agent, "name" | "branch" | "worktreePath" | "provider">;
	project?: string;
	/** What was said in its conversation is searched by itself (#3270), so
	 * its newest words find no row. */
	messagesSearched?: boolean;
}

/** The rows that hold `query`, in their order: in the agent's names,
 * provider, project, branch or checkout, or the newest words said
 * where messages are not searched by themselves.
 * It matches as Spaces search does (`spacesSearch.ts`). Nothing to search
 * for finds every row. */
export function findWorkConversations<A extends ListAgent, D extends ListDirect>(
	every: readonly WorkConversationRow<A, D>[],
	query: string,
	wordsOf: (row: WorkConversationRow<A, D>) => RowAgentWords,
): readonly WorkConversationRow<A, D>[] {
	const normalized = normalizeSpacesQuery(query);
	if (!normalized) return every;
	return every.filter((each) => {
		const { name, agent, project, messagesSearched } = wordsOf(each);
		const party = each.direct?.with.find((one) => one.kind === "agent");
		const provider = agent?.provider ?? party?.provider;
		return matchesSpacesQuery(normalized, [
			workRowName(each, name || undefined),
			agent?.name,
			agent?.branch,
			agent?.worktreePath,
			provider,
			provider && PROVIDERS[provider]?.label,
			project,
			party?.name,
			messagesSearched ? undefined : each.direct?.newest.text,
		]);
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

/** Where a row stands among the others: by its newest words, or, until its
 * agent has any, by when the agent was made. A new agent is so at the top
 * until others have newer words; its work since doesn't move it. */
function placedAt(row: WorkConversationRow): number | undefined {
	return row.atMs ?? row.agent?.startedAt;
}

/** The conversation the person just started (`startedKey`) comes before
 * all. Then what waits, then the newest words, a new agent among them by
 * when it was made. A pin doesn't move a row here: the pinned ones get
 * their own group (`organizeWorkRows`), after what waits. Among those that
 * said nothing yet and whose making
 * wasn't recorded: a session that goes on before one this app can't reach,
 * then agents that lead others, then the one active last. The sort is
 * stable, so the rest keep the order the agents started in. */
function compareRows(a: WorkConversationRow, b: WorkConversationRow, startedKey?: string): number {
	const at = placedAt(a);
	const other = placedAt(b);
	return (
		Number(b.key === startedKey) - Number(a.key === startedKey) ||
		Number(b.waits) - Number(a.waits) ||
		Number(at === undefined) - Number(other === undefined) ||
		(other ?? 0) - (at ?? 0) ||
		Number(b.agent?.session === "live") - Number(a.agent?.session === "live") ||
		Number(b.agent?.leads === true) - Number(a.agent?.leads === true) ||
		compareRecentActivity(a.agent ?? {}, b.agent ?? {})
	);
}

/** What the list knows of an agent's session from the state the app shows
 * of it. */
export function sessionOfState(state: AgentDisplayState | undefined): ListAgent["session"] {
	return state === "exited" ? "ended" : !state || state === "unknown" ? "unreached" : "live";
}

/** Nobody knows whether the agent has a message of the person's (#4301), and
 * its row waits for them over it: on top, counted, and not to be hidden. A
 * stopped agent takes nothing until someone resumes it, so its row only says
 * so, in its place, and waits like the others once the agent runs again. One
 * that exited by itself waits for the person over that (`needsPerson`). One
 * at rest is not stopped, also where its computer doesn't answer and its
 * session reads as ended. Nor is one that no agent of the list is paired
 * with: nobody knows that it stopped. */
export function unconfirmedWaits(
	agent: Pick<ListAgent, "session" | "restingSince"> | undefined,
	direct: TeamRecentConversation | undefined,
): boolean {
	const stopped = agent?.session === "ended" && agent.restingSince === undefined;
	return direct !== undefined && readerMessageUnconfirmed(direct) && !stopped;
}

function row<A extends ListAgent, D extends ListDirect>(
	key: string,
	agent: A | undefined,
	direct: D | undefined,
	startWaits = false,
	unlistedWaits = false,
): WorkConversationRow<A, D> {
	const waits = startWaits || unlistedWaits || agent?.needsPerson === true
		|| (direct !== undefined && waitsForPerson(direct)) || unconfirmedWaits(agent, direct);
	const atMs = direct?.newest.atMs;
	return {
		key,
		...(agent ? { agent } : {}),
		...(direct ? { direct } : {}),
		waits,
		...(startWaits ? { startWaits } : {}),
		...(unlistedWaits ? { unlistedNeedsPerson: true as const } : {}),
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

/** A row as told apart from the others by what it reads. */
export interface NamedWorkRow {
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
	rows: readonly NamedWorkRow[],
): ReadonlyMap<string, readonly string[]> {
	const details = new Map<string, string[]>();
	for (const group of groupsOf(rows, (row) => row.name)) {
		if (new Set(group.map((row) => row.computer)).size < 2) continue;
		for (const row of group) details.set(row.key, [row.computer]);
	}
	const reads = (row: NamedWorkRow) => JSON.stringify([row.name, ...(details.get(row.key) ?? [])]);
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

/** An agent as a found message names it: `reads` is all it says before its
 * detail. An agent this app doesn't list has neither place nor start. */
export interface AlikeAgent {
	key: string;
	reads: string;
	branch?: string;
	worktreePath?: string;
	startedAt?: number;
	/** The conversation's newest message, supplied only for an unlisted agent. */
	lastMessageAt?: number;
}

type AgentDetail = { where: string } | { startedAt: number } | { lastMessage: string };

/** What tells agents that read alike apart, by conversation key: their branch or
 * folder where every one has its own, else when each started, or its branch
 * or folder where that is not known. An unlisted agent's last message
 * dates the conversation without claiming anything about its session. */
export function alikeAgentDetails(
	agents: readonly AlikeAgent[],
	language = "en",
	nowMs = Date.now(),
): ReadonlyMap<string, AgentDetail> {
	const details = new Map<string, AgentDetail>();
	for (const group of groupsOf(agents, (agent) => agent.reads)) {
		const branch = (agent: AlikeAgent) => agent.branch ?? "";
		const folder = (agent: AlikeAgent) => pathBasename(agent.worktreePath ?? "", "");
		const apart = [branch, folder].find((of) => new Set(group.map(of)).size === group.length);
		const messages: { key: string; atMs: number; when: string }[] = [];
		for (const agent of group) {
			const where = apart ? apart(agent) : branch(agent) || folder(agent);
			if (!apart && agent.startedAt !== undefined) details.set(agent.key, { startedAt: agent.startedAt });
			else if (where) details.set(agent.key, { where });
			else if (agent.lastMessageAt !== undefined) {
				const atMs = agent.lastMessageAt;
				// Keep the usual clock and weekday labels. Shorten older dates until two read alike.
				const when = Math.abs(daysBefore(atMs, nowMs)) < 7
					? momentLabelIn(language, atMs, nowMs)
					: formatMomentIn(language, "date", { month: "short", day: "numeric" }, atMs);
				details.set(agent.key, { lastMessage: when });
				messages.push({ key: agent.key, atMs, when });
			}
		}
		for (const same of groupsOf(messages, (each) => each.when)) {
			for (const { key, atMs } of same) details.set(key, { lastMessage: momentLabelIn(language, atMs, nowMs) });
		}
	}
	return details;
}

/** The groups of two or more rows that `by` names alike, in list order. */
function groupsOf<R>(rows: readonly R[], by: (row: R) => string): R[][] {
	const groups = new Map<string, R[]>();
	for (const row of rows) {
		const key = by(row);
		const group = groups.get(key);
		if (group) group.push(row);
		else groups.set(key, [row]);
	}
	return [...groups.values()].filter((group) => group.length > 1);
}
