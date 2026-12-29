/**
 * The phone's Work list (#3089): one row per conversation with an agent, in
 * the desktop Work list's order and groups (`@/lib/work/conversationList`,
 * `@/lib/work/workSections`). What waits for the person is on top, then the
 * person's pins, then each project's agents, a lead before its workers.
 *
 * Its rows are the agents home lists (`homeRows`) and the conversations their
 * computers keep (`personalInbox.ts`, #2824). An agent only a person can move
 * forward carries its card (`openRequests`), whose approval the row
 * answers in place. `openRequests` makes a card from the needs-person authority
 * (`needsPersonOf`) for an agent on a computer that answers, and the row
 * waits on it as the desktop's does (`needsPersonOnWork`, #3407): an exit
 * its Host recorded for the process only while the person's message is the
 * newest in their conversation with it. Agents the desktop's list leaves
 * out, ones that ended and said nothing, are found by Search, and none of
 * them waits. This file decides and draws nothing on screen.
 */

import {
	type AgentDisplayState,
	isFailedDisplayState,
} from "@/lib/agents/agentStateModel";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import {
	readerMessageUnanswered,
	readerMessageUnconfirmed,
	readerMessageWaits,
	type RecentListRow,
	type RecentSource,
	recentAgent,
	recentList,
	waitsForPerson,
} from "@/lib/team/recentConversations";
import {
	agentKey,
	workAgentName,
	type ListAgent,
	type ListDirect,
	type WorkConversationRow,
	workConversationList,
} from "@/lib/work/conversationList";
import type { AgentNow } from "@/lib/work/agentNow";
import { type RowAgentAway, rowAgentNow } from "@/lib/work/rowAgentNow";
import { moment } from "@/lib/team/client/wireReaders";
import { needsPersonOnWork, unansweredBy } from "@/lib/work/workNeedsPerson";
import { collectActiveLeadKeys, isFinishedWorkRow, quietAt, quietSince, type WorkFinishFacts } from "@/lib/work/finishedAgents";
import type { SessionUnfinished } from "@/lib/work/unfinishedCopy";
import { unfinishedKey } from "@/lib/work/unfinishedKey";
import { changeRow, leadsFirst, noChoices, organizeWorkRows, rowChoices, type WorkListChoices, type WorkRowProject } from "@/lib/work/workSections";
import { presentationAllowsUnfinished } from "./unfinishedNotice";
import { opensFromWork, type UnifiedSource } from "./allSessions";
import type { RecentFailedStart } from "@/lib/team/teamModel";
import type { CensusModel } from "./censusView";
import { type FolderCard, folderCards } from "./homeFolderQuestion";
import { type KeyAskCard, keyAskCards } from "./homeKeyAsk";
import { homeNodeOf, managerNodeOf } from "./homeRelations";
import { accountId, type HeldAccounts } from "./hostAccounts";
import { agentPlace, isServer } from "./personalPlaces";
import {
	type HomeRow,
	goesOnAfterFault,
	homeRowDisplayState,
	homeRows,
	markedAgentId,
	type NeedsYouCard,
	openRequests,
} from "./homeProjection";

export const FINISHED_GROUP = "finished";

/** The rows that stand under Finished, by the desktop's rule: agents that
 * ended or were removed at once, and live (including resting) ones with a
 * confirmed turn from their deadline on. A worker's deadline will also
 * reconsider its lead, even through nested teams. */
export function finishedWorkRows<R extends WorkConversationRow>(
	rows: readonly R[],
	choices: WorkListChoices,
	states: Readonly<Record<string, AgentDisplayState | undefined>>,
	facts: WorkFinishFacts,
) {
	const finished: R[] = [];
	let nextFinish: number | undefined;
	const active = collectActiveLeadKeys(rows, choices, states, facts);
	const afterDeadlines = { ...facts, nowMs: Infinity };
	for (const row of rows) {
		// Check all the same exclusions before arming a future deadline.
		if (!isFinishedWorkRow(row, choices, states, active, afterDeadlines)) continue;
		const at = row.agent?.session === "live" ? quietAt(row) : facts.nowMs;
		if (at <= facts.nowMs) finished.push(row);
		else if (at < (nextFinish ?? Infinity)) nextFinish = at;
	}
	return { finished, nextFinish };
}

export interface FailedStart extends RecentFailedStart {
	readonly agentId: string;
	readonly name: string;
	readonly providerId: string;
	readonly projectName?: string;
	readonly hubId: string;
	readonly computer: string;
	readonly reachable: boolean;
	/** The phone can remove it: not one on a server, which the desktop does. */
	readonly removable: boolean;
	/** The choice to apply only if this exact removal is confirmed. */
	readonly hideOnRemove?: WorkListChoices["hidden"];
}

/** One row of the list. */
export interface WorkItem {
	/** Names the row while its agent comes or goes. */
	readonly key: string;
	/** Its agent as home lists it, when it does. */
	readonly view?: HomeRow;
	readonly failedStart?: FailedStart;
	/** Its conversation with the person, when the agent said something. */
	readonly talk?: RecentListRow;
	/** What its agent asks the person, or why it stopped, when its computer
	 * says. */
	readonly card?: NeedsYouCard;
	/** What its agent asks while its lead may still answer: shown where the
	 * person opens the agent, not on the row. */
	readonly asksLead?: NeedsYouCard;
	/** Something waits for the person: words not read, a question with no
	 * answer, or a wait only they can end. */
	readonly waits: boolean;
	/** Its agent's last turn was stopped before it was done, as its computer
	 * read it: why the row still stands here. */
	readonly stopped?: boolean;
	/** Quiet unfinished-agent notice from its backend (#4859). */
	readonly unfinished?: SessionUnfinished;
	/** When its newest word came, else when its agent was last active. */
	readonly atMs?: number;
	readonly pinned: boolean;
}

/** The rows under one heading: the ones the person pinned, one project's,
 * or the rows whose project no computer names. */
export interface WorkItemGroup {
	/** Names it among the list's groups: its fold is kept by it. */
	readonly key: string;
	/** A project's name; absent for the pinned ones and where no project is
	 * known. */
	readonly name?: string;
	/** The rows the person pinned, as the list orders them. */
	readonly pinned?: true;
	readonly items: readonly WorkItem[];
	/** The rows that stand under their lead, the row before them, by
	 * `WorkItem.key`. */
	readonly under: ReadonlySet<string>;
}

export interface WorkList {
	/** The rows on top, under no heading: the conversation the person just
	 * started, then what waits for them. */
	readonly top: readonly WorkItem[];
	/** Every other row of the desktop's list, in its groups: the pinned
	 * ones, each project by name, then the rows of no known project. A
	 * project is its name: one repository on several computers is one group. */
	readonly groups: readonly WorkItemGroup[];
	/** The agents that list leaves out, newest activity first: reached by
	 * Search only. */
	readonly others: readonly WorkItem[];
	/** The next time any group can change without news from a computer. */
	readonly nextFinish?: number;
	/** How many rows wait for the person. */
	readonly waiting: number;
}

interface WorkAgent extends ListAgent {
	readonly view: HomeRow;
}

/** An agent this phone can't reach, or hasn't yet, is not called ended. One
 * whose computer lists it ended is, and so is one whose provider the Host
 * recorded exiting on its own: that terminal has no agent left in it. */
function sessionOf(view: HomeRow): ListAgent["session"] {
	const state = workRowState(view);
	if (state === "exited") return "ended";
	return !view.row.source.reachable || state === "unknown" ? "unreached" : "live";
}

/** A row key's own spelling, kept apart from the conversations'. */
const rowKey = (view: HomeRow): string => `row\n${view.row.key}`;

export interface WorkListOptions {
	readonly now?: number;
	/** A conversation to put on top of all but the pinned ones, by its key
	 * (`recentKey`): one the person just started (#3125), for as long as it
	 * leads (`leadingTalk` in `homeListing.ts`). */
	readonly first?: string;
}

type WorkRow = WorkConversationRow<WorkAgent, ListDirect>;

function activeUnfinishedOf(
	view: HomeRow | undefined,
	dismissed?: CensusModel["unfinishedChoices"],
): SessionUnfinished | undefined {
	const entry = view?.unfinished;
	if (!view || !entry) return undefined;
	const source = view.row.source;
	const hubId = view.listedBy?.hubId ?? (source.kind === "hub" ? source.hubId : undefined);
	const agentId = markedAgentId(view);
	if (hubId && agentId && dismissed?.isDismissed(hubId, agentId, entry.episode)) {
		return undefined;
	}
	if (
		!presentationAllowsUnfinished({
			reachable: source.reachable,
			displayState: workRowState(view),
			hasNeed: view.need !== undefined,
			asksLead: view.asksLead !== undefined,
			switchingAccount: view.switchingAccount,
			heldPrompts: view.heldPrompts,
			terminalDialog: view.terminalDialog,
			continuesAtMs: view.continuesAtMs,
			recoveryFault: view.recoveryFault,
		})
	) {
		return undefined;
	}
	return entry;
}

function workList(
	rows: readonly HomeRow[],
	said: readonly RecentSource[],
	cards: readonly NeedsYouCard[],
	{ first, now = Date.now() }: WorkListOptions,
	notSent: CensusModel["notSent"],
	held?: HeldAccounts["hubs"],
	choices: WorkListChoices = noChoices,
	unfinishedChoices?: CensusModel["unfinishedChoices"],
): WorkList {
	const cardOf = new Map(cards.map((card) => [card.view.row.key, card]));
	// Agent IDs belong to a place. A conversation elsewhere must not take
	// the place of this row's transcript or its own way to write.
	const ids = new Set<string>();
	const listed = rows.map((view) => {
		const profile = agentPlace(view.row.source);
		const marked = markedAgentId(view);
		const id = marked !== undefined && !ids.has(agentKey(profile, marked)) ? marked : rowKey(view);
		ids.add(agentKey(profile, id));
		return { view, id, profile };
	});
	// Prefer a lead in the worker's place. A lead can also manage workers on
	// another backend, including a server the phone reaches by SSH.
	const localLead = new Map<string, string>();
	const anyLead = new Map<string, string>();
	for (const { view, id, profile } of listed) {
		const node = homeNodeOf(view);
		const local = agentKey(profile, node);
		const key = agentKey(profile, id);
		if (!localLead.has(local)) localLead.set(local, key);
		if (!anyLead.has(node)) anyLead.set(node, key);
	}
	const projectOfAgent = new Map<string, string>();
	const talked = recentList(said);
	const unanswered = unansweredBy(talked.map((talk) => talk.row));
	const agents = listed.map(({ view, id, profile }): WorkAgent => {
		const manager = managerNodeOf(view);
		const lead = manager === undefined ? undefined : localLead.get(agentKey(profile, manager)) ?? anyLead.get(manager);
		const card = cardOf.get(view.row.key);
		if (view.projectName) projectOfAgent.set(id, view.projectName);
		return {
			id,
			profile,
			// A stable tie keeps older computers' pins in activity order.
			...(view.pinned === true ? { pinned: view.pinOrder ?? Number.MAX_SAFE_INTEGER } : {}),
			managed: (view.agent?.path?.length ?? 0) > 0,
			...(lead === undefined || lead === agentKey(profile, id) ? {} : { lead }),
			leads: view.agent?.managed !== undefined,
			needsPerson: card?.view.need !== undefined && needsPersonOnWork(card.view.need, unanswered.has(id)),
			session: sessionOf(view),
			...(view.activityAt === undefined ? {} : { activityAt: view.activityAt }),
			...(view.restingSinceMs === undefined ? {} : { restingSince: view.restingSinceMs }),
			view,
		};
	});
	const talks = new Map<string, RecentListRow>();
	const starts = new Map<string, { sinceMs: number; failed: FailedStart }>();
	const directs = talked.map((talk): ListDirect => {
		talks.set(talk.key, talk);
		const { row, source } = talk;
		const profile = accountId(source.id, held);
		const party = recentAgent(row);
		if (row.failedStart && party?.agentId) {
			const key = agentKey(profile, party.agentId);
			if (!ids.has(key)) starts.set(key, {
				sinceMs: row.failedStart.startFailedAtMs,
				failed: {
					...row.failedStart, agentId: party.agentId, name: workAgentName(party),
					providerId: party.provider ?? "", projectName: party.project,
					hubId: source.id, computer: source.label, reachable: source.reachable, removable: !isServer(source.id),
				},
			});
		}
		return {
			...row, key: talk.key, source: { profile },
			...(notSent?.has(talk.key) ? { notSent: true } : {}),
		};
	});
	const list = workConversationList(agents, directs, undefined, starts);
	const unfinishedByKey: Record<string, SessionUnfinished> = Object.create(null);
	for (const row of list.every) {
		const view = row.agent?.view;
		const entry = activeUnfinishedOf(view, unfinishedChoices);
		if (row.agent && entry) {
			unfinishedByKey[unfinishedKey(row.agent.profile, row.agent.id)] = entry;
		}
	}
	const visibleRows = (() => {
		if (Object.keys(unfinishedByKey).length === 0 || list.every.length === list.rows.length) {
			return list.rows;
		}
		const shownRows = new Set(list.rows);
		// Only keep DM-less ended leads that manage an unfinished agent, so
		// unrelated DM-less ended leads of quiet live children stay hidden.
		const keepLeads = new Set<string>();
		const byAgent = new Map<string, WorkRow>();
		for (const row of list.every) {
			if (row.agent) byAgent.set(unfinishedKey(row.agent.profile, row.agent.id), row);
		}
		for (const row of list.every) {
			if (!row.agent || unfinishedByKey[unfinishedKey(row.agent.profile, row.agent.id)] === undefined) {
				continue;
			}
			let managerId = row.agent.view.managerAgentId;
			const seen = new Set<string>([row.agent.id]);
			while (managerId && !seen.has(managerId)) {
				seen.add(managerId);
				const lead = byAgent.get(unfinishedKey(row.agent.profile, managerId));
				if (!lead) break;
				keepLeads.add(lead.key);
				managerId = lead.agent?.view.managerAgentId;
			}
		}
		return list.every.filter(
			(row) =>
				shownRows.has(row) ||
				(row.agent !== undefined &&
					unfinishedByKey[unfinishedKey(row.agent.profile, row.agent.id)] !== undefined) ||
				keepLeads.has(row.key),
		);
	})();
	const shown = new Set<string>();
	const keys = new Set<string>();
	const itemOf = new Map<WorkRow, WorkItem>();
	const settled = new Map<string, boolean>();
	const states: Record<string, AgentDisplayState> = Object.create(null);
	for (const row of visibleRows) {
		const { agent, direct } = row;
		const view = agent?.view;
		const failedStart = starts.get(row.key)?.failed;
		if (failedStart) {
			const start = failedStart.stage === "folder_not_trusted" && rowChoices(row, choices).canHide
				? { ...failedStart, hideOnRemove: changeRow(noChoices, row, { operation: "hide" }).hidden }
				: failedStart;
			itemOf.set(row, { key: row.key, failedStart: start, waits: row.waits, pinned: false, atMs: failedStart.startFailedAtMs });
			continue;
		}
		const talk = direct && talks.get(direct.key);
		const unfinished = agent ? unfinishedByKey[unfinishedKey(agent.profile, agent.id)] : undefined;
		// A lifecycle alone can look idle. A request for a lead and a
		// recovering error also wear a waiting mark on the phone. A cloud turn
		// can outlive its agent's client.
		const at = view?.settledAtMs ?? view?.stoppedAtMs;
		let stopped = false;
		if (view && (view.asksLead || view.switchingAccount || view.heldPrompts || view.terminalDialog ||
			view.cloudTurnUnconfirmed === true || unfinished !== undefined)) {
			settled.set(row.key, false);
		} else if (agent?.session === "live" && view && (!talk || (talk.source.reachable && talk.key !== first)) &&
			moment(at) && at > 0 && at === quietSince(row) && !view.need &&
			(view.displayState === "waiting" || view.restingSinceMs !== undefined) && workRowState(view) === "waiting") {
			states[agent.id] = "waiting";
			settled.set(row.key, view.settledAtMs !== undefined);
			// Words that wait for the person come before why the row stays.
			stopped = view.settledAtMs === undefined && !row.waits && !rowChoices(row, choices).markedUnread;
		}
		if (view) shown.add(view.row.key);
		// Two conversations with one agent, from two computers, keep a row
		// each.
		const key = keys.has(row.key) && row.direct ? row.direct.key : row.key;
		keys.add(key);
		itemOf.set(
			row,
			{
				...item(key, view, talk, view && cardOf.get(view.row.key), row.waits, row.atMs),
				...(stopped ? { stopped } : {}),
				...(unfinished ? { unfinished } : {}),
			},
		);
	}
	const items = (group: readonly WorkRow[]) => group.flatMap((row) => itemOf.get(row) ?? []);
	// A conversation with an agent whose row stands elsewhere, such as a
	// second computer's with it, is of that agent's project too.
	const projectOf = (row: WorkRow): WorkRowProject | undefined => {
		const talkedTo = row.direct && recentAgent(row.direct)?.agentId;
		const name = row.agent?.view.projectName ?? (talkedTo === undefined ? undefined : projectOfAgent.get(talkedTo));
		return name ? { id: name, name } : undefined;
	};
	const { finished, nextFinish } = finishedWorkRows(visibleRows, choices, states, {
		nowMs: now,
		turns: settled,
		unfinished: unfinishedByKey,
	});
	const folded = new Set(finished);
	const organized = organizeWorkRows(folded.size ? {
		rows: visibleRows.filter((row) => !folded.has(row)),
		every: list.every.filter((row) => !folded.has(row)),
	} : { rows: visibleRows, every: list.every }, choices, projectOf);
	for (const row of organized.hidden) itemOf.delete(row);
	if (finished.length) organized.groups.push({ key: FINISHED_GROUP, section: false, ...leadsFirst(finished) });
	let top = items(organized.urgent);
	let groups = organized.groups.map(
		(group): WorkItemGroup => ({
			key: group.key,
			...(group.name === undefined ? {} : { name: group.name }),
			...(group.pinned ? { pinned: true } : {}),
			items: items(group.rows),
			under: new Set(items(group.rows.filter((row) => row.agent && group.under.has(row.key))).map((each) => each.key)),
		}),
	);
	// The conversation just started stands on top, out of its group: a group
	// may be far down the list, or folded.
	const started = first === undefined ? undefined : [...itemOf.values()].find((each) => each.talk?.key === first);
	if (started && !started.pinned) {
		top = [started, ...top.filter((each) => each !== started)];
		groups = groups.flatMap((group) => {
			if (!group.items.includes(started)) return [group];
			const kept = group.items.filter((each) => each !== started);
			return kept.length ? [{ ...group, items: kept }] : [];
		});
	}
	const others = rows
		.filter((view) => !shown.has(view.row.key))
		.map((view) => item(rowKey(view), view, undefined, cardOf.get(view.row.key), false, undefined))
		.sort((a, b) => (b.atMs ?? 0) - (a.atMs ?? 0));
	return { top, groups, others, nextFinish, waiting: [...itemOf.values()].filter((each) => each.waits).length };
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
		...(card ? (card.view.need ? { card } : { asksLead: card }) : {}),
		waits,
		...(at === undefined ? {} : { atMs: at }),
		pinned: view?.pinned === true,
	};
}

/** What a row calls its agent: home's title for it, else the name its
 * conversation gives it. Undefined when neither says. */
export function workItemName(item: WorkItem): string | undefined {
	if (item.failedStart) return item.failedStart.name;
	if (item.view) return item.view.row.title;
	const party = item.talk && recentAgent(item.talk.row);
	return party?.name ?? party?.agentId;
}

/** The newest words of the row's conversation, as one paragraph. */
export function workItemWords(item: WorkItem): string | undefined {
	const text = item.talk?.row.newest.text.replace(/\s+/g, " ").trim();
	return text || undefined;
}

/** The state a row's mark shows: one whose provider its Host recorded
 * exiting on its own ended, whatever its last state read, as `needsPersonOf`
 * lets that record win. */
export function workRowState(view: HomeRow): AgentDisplayState {
	return view.need?.reason === "unexpected_exit" ? "exited" : homeRowDisplayState(view);
}

/** What a row with a conversation says of its agent, by the desktop row's
 * rule (`rowAgentNow`): that it isn't running, exited unexpectedly or can't
 * be reached, where that changes what the person should expect. Its agent's
 * computer is the one that can't be reached, else, for a conversation whose
 * agent no listing names, as an unreachable computer's names none, the
 * computer that keeps it. A row with no conversation says what ended it as
 * before. */
export function workItemAway(item: WorkItem): RowAgentAway | undefined {
	const talk = item.talk;
	if (!talk) return undefined;
	const view = item.view;
	const session = view ? sessionOf(view) : "unreached";
	const restingSinceMs = view?.agent?.restingSinceMs;
	// A message of which nobody knows whether it arrived waits for nothing:
	// its row says that instead (#4301).
	const messageWaits = readerMessageWaits(talk.row) && !readerMessageUnconfirmed(talk.row);
	// One that rests says so before its words (`rowStateWords`, #3928); while
	// the person's message waits for it, the row says both at once.
	if (session === "live" && !(restingSinceMs !== undefined && messageWaits)) return undefined;
	const now = rowAgentNow(
		{
			kind: "away",
			display: session === "unreached" ? "unknown" : "exited",
			...(restingSinceMs === undefined ? {} : { restingSinceMs }),
		},
		{
			words: true,
			messageWaits,
			unanswered: readerMessageUnanswered(talk.row),
			wordsWait: waitsForPerson(talk.row),
			unreachable: !(view ? view.row.source.reachable : talk.source.reachable),
			exitedAlone: exitedOnItsOwn(view?.need),
		},
	);
	return now && "messageWaits" in now ? now : undefined;
}

/** That a row's conversation gives way to why its agent stopped, or that its
 * computer moves it on by itself, by the desktop row's rule (`rowAgentNow`,
 * #4550). `continues`: the row's state words say when, or that it switches
 * account (`rowStateWords`). Only a computer that answers says either, and
 * an ended agent's row says that instead (`workItemAway`). */
export function workItemStop(item: WorkItem, nowMs: number): "limit" | "stopped" | "continues" | undefined {
	const { talk, view } = item;
	if (!talk || !view?.row.source.reachable || workRowState(view) === "exited") return undefined;
	// A computer's open app sends an agent it continues after a usage limit as
	// waiting, and its hub alone sends the error.
	const continues = isFailedDisplayState(view.displayState) || view.displayState === "waiting" ? view.continuesAtMs : undefined;
	const now: AgentNow | undefined =
		view.need?.reason === "error"
			? { kind: "waits", display: view.displayState === "limit" ? "limit" : "error" }
			: view.need !== undefined
				? undefined
				: view.switchingAccount
					? { kind: "responding", display: "connecting", switchingAccount: true }
					: goesOnAfterFault(view, nowMs) || (continues !== undefined && continues > nowMs)
						? { kind: "continues", atMs: continues ?? nowMs }
						: undefined;
	const said = rowAgentNow(now, {
		words: true,
		messageWaits: readerMessageWaits(talk.row),
		unanswered: readerMessageUnanswered(talk.row),
		wordsWait: waitsForPerson(talk.row),
		asks: (talk.row.asking ?? 0) > 0,
		unreachable: false,
	});
	if (!said) return undefined;
	if (said.kind === "stopped") return said.atLimit ? "limit" : "stopped";
	return "continues";
}

/** The paired computer whose list or conversations hold the row. */
export function workItemComputer(item: WorkItem): string | undefined {
	if (item.failedStart) return item.failedStart.computer;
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
	return source && opensFromWork(source) ? { source } : undefined;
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
	return [...list.top, ...list.groups.flatMap((group) => group.items), ...list.others];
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

const working = (item: WorkItem): boolean => item.view !== undefined && workRowState(item.view) === "working";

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
		const haystack = [workItemName(item), workItemWords(item), item.view?.projectName ?? item.failedStart?.projectName]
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
		pinned: items.filter((each) => each.pinned).length,
		computers: [...computers],
	};
}

/** Home as the Work list draws it: every row its computers list,
 * whatever Space a computer seats it in, the agents that wait on the person,
 * and the server keys and the folders that do. */
export function projectWork(
	model: Pick<CensusModel, "census" | "hubs" | "layout" | "held" | "arranged" | "said" | "chatPending" | "chatFailures" | "notSent" | "choices" | "unfinishedChoices">,
	options: WorkListOptions = {},
): {
	readonly rows: readonly HomeRow[];
	readonly list: WorkList;
	readonly keys: readonly KeyAskCard[];
	readonly folders: readonly FolderCard[];
} {
	const { rows } = homeRows(model);
	return {
		rows,
		list: workList(rows, model.said ?? [], openRequests(rows, model.chatPending, model.chatFailures), options, model.notSent, model.held?.hubs, model.choices, model.unfinishedChoices),
		keys: keyAskCards(model.hubs),
		folders: folderCards(model.hubs),
	};
}
