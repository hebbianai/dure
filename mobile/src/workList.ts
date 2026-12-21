/**
 * The phone's Work list (#3089): one row per conversation with an agent, in
 * the desktop Work list's order (`@/lib/work/conversationList`), the person's
 * pins first. What waits for the person is on top of the rest, then the
 * newest words.
 *
 * Its rows are the agents home lists (`homeRows`) and the conversations their
 * computers keep (`personalInbox.ts`, #2824). An agent only a person can move
 * forward carries its Needs you card (`needsYou`), whose approval the row
 * answers in place. Agents the desktop's list leaves out, such as a lead's
 * workers and ended ones, are found by Search. This file decides and draws
 * nothing on screen.
 */

import {
	type RecentListRow,
	type RecentSource,
	recentAgent,
	recentList,
} from "@/lib/team/recentConversations";
import { type ListAgent, type ListDirect, workConversationList } from "@/lib/work/conversationList";
import type { UnifiedSource } from "./allSessions";
import { opensChatOnly } from "./chat";
import type { CensusModel } from "./censusView";
import { type KeyAskCard, keyAskCards } from "./homeKeyAsk";
import {
	type HomeRow,
	homeRowDisplayState,
	homeRows,
	markedAgentId,
	type NeedsYouCard,
	needsYou,
} from "./homeProjection";

/** One row of the list. */
export interface WorkItem {
	/** Names the row while its agent comes or goes. */
	readonly key: string;
	/** Its agent as home lists it, when it does. */
	readonly view?: HomeRow;
	/** Its conversation with the person, when the agent said something. */
	readonly talk?: RecentListRow;
	/** Why only the person can move its agent forward, when that is so. */
	readonly card?: NeedsYouCard;
	/** Something waits for the person: words not read, a question with no
	 * answer, or a wait only they can end. */
	readonly waits: boolean;
	/** When its newest word came, else when its agent was last active. */
	readonly atMs?: number;
	readonly pinned: boolean;
}

export interface WorkList {
	/** The rows the person pinned, as the list orders them. */
	readonly pinned: readonly WorkItem[];
	/** Every other row of the desktop's list. */
	readonly rest: readonly WorkItem[];
	/** The agents that list leaves out, newest activity first: reached by
	 * Search only. */
	readonly others: readonly WorkItem[];
	/** How many rows wait for the person. */
	readonly waiting: number;
}

interface WorkAgent extends ListAgent {
	readonly view: HomeRow;
}

/** An agent this phone can't reach, or hasn't yet, is not called ended. */
function sessionOf(view: HomeRow): ListAgent["session"] {
	const state = homeRowDisplayState(view);
	if (state === "exited") return "ended";
	return !view.row.source.reachable || state === "unknown" ? "unreached" : "live";
}

/** A row key's own spelling, kept apart from the conversations'. */
const rowKey = (view: HomeRow): string => `row\n${view.row.key}`;

export interface WorkListOptions {
	/** A conversation to put first among the rows not pinned, by its key
	 * (`recentKey`): one the person just started (#3125). */
	readonly first?: string;
}

function workList(
	rows: readonly HomeRow[],
	said: readonly RecentSource[],
	cards: readonly NeedsYouCard[],
	{ first }: WorkListOptions = {},
): WorkList {
	const cardOf = new Map(cards.map((card) => [card.view.row.key, card]));
	// A conversation names its agent by its id alone, as home matched them
	// (`homeTalks`): one agent is listed once among every computer.
	const ids = new Set<string>();
	const agents = rows.map((view): WorkAgent => {
		const marked = markedAgentId(view);
		const id = marked !== undefined && !ids.has(marked) ? marked : rowKey(view);
		ids.add(id);
		return {
			id,
			profile: "",
			managed: (view.agent?.path?.length ?? 0) > 0,
			leads: view.agent?.managed !== undefined,
			needsPerson: cardOf.has(view.row.key),
			session: sessionOf(view),
			...(view.activityAt === undefined ? {} : { activityAt: view.activityAt }),
			view,
		};
	});
	const talks = new Map<string, RecentListRow>();
	const directs = recentList(said).map((talk): ListDirect => {
		talks.set(talk.key, talk);
		return { ...talk.row, key: talk.key, source: { profile: "" } };
	});
	const listed = new Set<string>();
	const keys = new Set<string>();
	const items = workConversationList(agents, directs).rows.map((row): WorkItem => {
		const view = row.agent?.view;
		if (view) listed.add(view.row.key);
		// Two conversations with one agent, from two computers, keep a row
		// each.
		const key = keys.has(row.key) && row.direct ? row.direct.key : row.key;
		keys.add(key);
		return item(key, view, row.direct && talks.get(row.direct.key), view && cardOf.get(view.row.key), row.waits, row.atMs);
	});
	const others = rows
		.filter((view) => !listed.has(view.row.key))
		.map((view) => {
			const card = cardOf.get(view.row.key);
			return item(rowKey(view), view, undefined, card, card !== undefined, undefined);
		})
		.sort((a, b) => (b.atMs ?? 0) - (a.atMs ?? 0));
	const rest = items.filter((each) => !each.pinned);
	const lead = first === undefined ? -1 : rest.findIndex((each) => each.talk?.key === first);
	if (lead > 0) rest.unshift(...rest.splice(lead, 1));
	return {
		pinned: [...items, ...others].filter((each) => each.pinned),
		rest,
		others: others.filter((each) => !each.pinned),
		waiting: items.filter((each) => each.waits).length,
	};
}

function item(
	key: string,
	view: HomeRow | undefined,
	talk: RecentListRow | undefined,
	card: NeedsYouCard | undefined,
	waits: boolean,
	atMs: number | undefined,
): WorkItem {
	const at = atMs ?? view?.activityAt;
	return {
		key,
		...(view ? { view } : {}),
		...(talk ? { talk } : {}),
		...(card ? { card } : {}),
		waits,
		...(at === undefined ? {} : { atMs: at }),
		pinned: view?.pinned === true,
	};
}

/** What a row calls its agent: home's title for it, else the name its
 * conversation gives it. Undefined when neither says. */
export function workItemName(item: WorkItem): string | undefined {
	if (item.view) return item.view.row.title;
	const party = item.talk && recentAgent(item.talk.row);
	return party?.name ?? party?.agentId;
}

/** The newest words of the row's conversation, as one paragraph. */
export function workItemWords(item: WorkItem): string | undefined {
	const text = item.talk?.row.newest.text.replace(/\s+/g, " ").trim();
	return text || undefined;
}

/** The paired computer whose list or conversations hold the row. */
export function workItemComputer(item: WorkItem): string | undefined {
	const view = item.view;
	if (view) {
		const source = view.row.source;
		return view.listedBy?.label ?? (source.kind === "hub" ? source.hubLabel : source.serverLabel);
	}
	return item.talk?.source.label;
}

/** The way a row opens: its conversation, else its agent's session where it
 * opens, as home's rows did: a session ready to attach, or an agent whose
 * computer serves its chat. Undefined for a row that opens nothing now. */
export function workItemOpens(
	item: WorkItem,
): { readonly talk: RecentListRow } | { readonly source: UnifiedSource } | undefined {
	if (item.talk) return { talk: item.talk };
	const source = item.view?.row.source;
	return source?.reachable && (source.session.ready || opensChatOnly(source.session))
		? { source }
		: undefined;
}

/** A quick scope of Search. */
export type WorkScope =
	| { readonly kind: "waiting" }
	| { readonly kind: "working" }
	| { readonly kind: "pinned" }
	| { readonly kind: "computer"; readonly label: string };

export interface WorkSearch {
	readonly query: string;
	readonly scope?: WorkScope;
}

/** Every row Search reaches, in the list's order. */
export function workItems(list: WorkList): readonly WorkItem[] {
	return [...list.pinned, ...list.rest, ...list.others];
}

/** The names rows on more than one computer share: such a row says which
 * computer it is on, or two would look the same. */
export function namesOnSeveralComputers(list: WorkList): ReadonlySet<string> {
	const computers = new Map<string, Set<string | undefined>>();
	for (const item of workItems(list)) {
		const name = workItemName(item);
		if (name === undefined) continue;
		const seen = computers.get(name) ?? new Set();
		seen.add(workItemComputer(item));
		computers.set(name, seen);
	}
	return new Set([...computers].filter(([, seen]) => seen.size > 1).map(([name]) => name));
}

const working = (item: WorkItem): boolean =>
	item.view !== undefined && homeRowDisplayState(item.view) === "working";

/** Whether the row's agent works now and nothing waits for the person: its
 * conversation's row then says so, in place of its newest words. */
export function workItemWorks(item: WorkItem): boolean {
	return !item.waits && working(item);
}

function inScope(item: WorkItem, scope: WorkScope | undefined): boolean {
	switch (scope?.kind) {
		case undefined:
			return true;
		case "waiting":
			return item.waits;
		case "working":
			return working(item);
		case "pinned":
			return item.pinned;
		case "computer":
			return workItemComputer(item) === scope.label;
	}
}

/** The rows whose agent's name, newest words or project hold every word of
 * the query, in the scope, in the list's order. */
export function searchWork(list: WorkList, search: WorkSearch): readonly WorkItem[] {
	const words = search.query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
	return workItems(list).filter((item) => {
		if (!inScope(item, search.scope)) return false;
		if (words.length === 0) return true;
		const haystack = [workItemName(item), workItemWords(item), item.view?.projectName]
			.filter(Boolean)
			.join("\n")
			.toLocaleLowerCase();
		return words.every((word) => haystack.includes(word));
	});
}

/** How many rows each quick scope holds, and the computers to scope by, in
 * the order the list first names them. */
export function workScopes(list: WorkList): {
	readonly waiting: number;
	readonly working: number;
	readonly pinned: number;
	readonly computers: readonly string[];
} {
	const items = workItems(list);
	const computers = new Set<string>();
	for (const each of items) {
		const computer = workItemComputer(each);
		if (computer) computers.add(computer);
	}
	return {
		waiting: items.filter((each) => each.waits).length,
		working: items.filter(working).length,
		pinned: list.pinned.length,
		computers: [...computers],
	};
}

/** Home as the Work list draws it at `now`: every row its computers list,
 * whatever Space a computer seats it in, the agents that wait on the person,
 * and the server keys that do. */
export function projectWork(
	model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged" | "rests" | "said">,
	now: number,
	options: WorkListOptions = {},
): { readonly rows: readonly HomeRow[]; readonly list: WorkList; readonly keys: readonly KeyAskCard[] } {
	const { rows } = homeRows(model, now, true);
	return {
		rows,
		list: workList(rows, model.said ?? [], needsYou(rows), options),
		keys: keyAskCards(model.hubs),
	};
}
