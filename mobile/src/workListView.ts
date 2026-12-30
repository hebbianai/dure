/**
 * The Work list's parts (#3089): Search with its quick scopes at the top, a
 * row per conversation under its group's heading, an approval answered in
 * its row, and the foot with Settings, the connected computers and +. What
 * the rows are, their order and their groups is `workList.ts`; the screen
 * around them is `censusView.ts`.
 */

import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { isMonoRowDetail } from "@/lib/spaces/rowInfoLine";
import { readerMessageUnconfirmed, recentAgent, waitsForPerson } from "@/lib/team/recentConversations";
import { messageExcerpt } from "@/lib/work/messageExcerpt";
import type { RowAgentAway } from "@/lib/work/rowAgentNow";
import { shortIds } from "../../cli/lib/short-id.mjs";
import type { WorkMatches } from "./workMessageSearch";
import type { UnifiedRow } from "./allSessions";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconMessage from "./assets/icon-message-square.svg";
import iconPlus from "./assets/icon-plus-lg.svg";
import iconSearch from "./assets/icon-search.svg";
import iconSettings from "./assets/icon-settings.svg";
import iconX from "./assets/icon-x.svg";
import type { ChatRequestAnswer } from "./agentChatPending";
import type { ApprovalAnswer } from "./chat";
import { agentDot, element, glyph, groupHeading, loader, withMessageLang } from "./dom";
import { stateWords, workingWords } from "./workingTurn";
import { failureRowText } from "./agentRowText";
import { rowStateWords } from "./homeSessionRow";
import { t } from "./i18n";
import { bindPressHold, type PressHoldHooks } from "./pressHold";
import { providerGlyph } from "./providerGlyph";
import { isServer } from "./personalPlaces";
import { compactTime } from "./relativeTime";
import type { MenuAnchor } from "./sessionRowMenuPlacement";
import { holdsConversation, type LastConversation } from "./lastConversation";
import { drawParts, partsAround } from "./textParts";
import {
	FINISHED_GROUP,
	searchWork,
	type WorkItem,
	type WorkItemGroup,
	workItemComputer,
	workItemName,
	workItemAway,
	workItemOpens,
	workItemStop,
	workItemWords,
	workItemWorks,
	type WorkList,
	workRowState,
	type WorkScope,
	type WorkSearch,
	workScopes,
} from "./workList";
import { phoneQueueMatchesSearch, type PhoneQueuedEntry } from "./workQueue";
import { renderWorkQueueSearchSection } from "./workQueueView";
import {
	renderApprovalRow,
	renderQuestionRow,
	type WaitActions,
	waitExited,
	waitParts,
	waitShown,
	waitsInline,
	waitsOnApproval,
} from "./workWaits";
import { startPlace, startWords } from "./workFailedStart";
import { unfinishedRowParts } from "./unfinishedNotice";
import "./workList.css";

export interface WorkRowsModel {
	readonly list: WorkList;
	readonly now: number;
	/** This phone's answers to the rows' approvals, by `needsYouKey`. */
	readonly approvalAnswers: Readonly<Record<string, ApprovalAnswer>>;
	/** This phone's answers to chat-owned agent requests, by `needsYouKey`. */
	readonly chatAnswers?: Readonly<Record<string, ChatRequestAnswer>>;
	/** The session this phone is attaching to, whose row shows the loader. */
	readonly opening?: string;
	/** The conversation the list stands over, which its row shows open. */
	readonly current?: CurrentConversation;
	/** Names rows on several computers share (`namesOnSeveralComputers`). */
	readonly shared?: ReadonlySet<string>;
	/** The groups the person folded, by key (`workFolds.ts`). */
	readonly folded?: ReadonlySet<string>;
}

/** The conversation open under the list (`lastConversation.ts`). */
export type CurrentConversation = LastConversation;

export interface WorkRowGestures extends Pick<PressHoldHooks, "pressing"> {
	/** A listing that landed during a press may have removed or changed the target. */
	readonly currentItem?: (item: WorkItem) => WorkItem | undefined;
	/** Measure the row before opening its menu replaces the list. */
	readonly hold: (row: UnifiedRow, anchor: MenuAnchor) => void;
}

export interface WorkRowsActions extends WaitActions, Partial<WorkRowGestures> {
	readonly openFailedStart?: (key: string) => void;
	readonly openQueued?: (key: string) => void;
	readonly openTalk?: (talk: NonNullable<WorkItem["talk"]> & { match?: number }) => void;
	/** The person folded a group, or opened it again. */
	readonly fold?: (key: string, folded: boolean) => void;
}


/** The row's mark: its agent's provider, with the state riding on its corner
 * while nothing waits; a conversation with no agent listed wears the
 * message's. */
function lead(item: WorkItem, opening: boolean, namesState = false): HTMLElement {
	const mark = element("span", "session-row__lead work-row__lead");
	const view = item.view;
	if (opening) {
		mark.append(loader(12));
		return mark;
	}
	mark.append(
		item.failedStart ? providerGlyph(item.failedStart.providerId) : view ? providerGlyph(view.provider ?? view.row.source.session.provider_id) : glyph(iconMessage, 16),
	);
	const state = item.failedStart && item.failedStart.stage !== "folder_not_trusted" ? "error" : view && !item.waits ? workRowState(view) : undefined;
	const markState = state === "waiting" && view?.compactingSinceMs !== undefined ? "working" : state;
	if (markState && AGENT_STATUS_MARK[markState].onGlyph) {
		// Where the row's words name the state, the mark is not named again.
		const badge = agentDot(markState, { decorative: namesState });
		badge.classList.add("session-row__badge");
		mark.append(badge);
	}
	return mark;
}

function name(item: WorkItem): string {
	return workItemName(item) ?? t("talk.agent");
}

/** The server a row's conversation is kept on (#2824): its row names it, so
 * it is told apart from this computer's, whose own rows say only when. */
function server(item: WorkItem): string | undefined {
	const source = item.talk?.source;
	return source && isServer(source.id) ? source.label : undefined;
}

function time(item: WorkItem, now: number): HTMLElement | undefined {
	if (item.atMs === undefined) return undefined;
	const at = compactTime(item.atMs, now);
	const on = server(item);
	if (!on) return element("span", "work-row__time", at);
	// A long name gives way, before the agent's does; the time stays whole.
	const when = element("span", "work-row__time work-row__time--server");
	when.append(element("span", "work-row__where", on), element("span", "work-row__at", ` · ${at}`));
	return when;
}

/** Nobody knows whether the row's agent has a message of the person's
 * (#4301): the row says so, as the desktop's does, and waits for them
 * unless its agent is stopped (`unconfirmedWaits`). */
function deliveryUnconfirmed(item: WorkItem): boolean {
	const row = item.talk?.row;
	return row !== undefined && readerMessageUnconfirmed(row);
}

/** Its last turn ended because nobody confirmed the message, not because it
 * failed (#4817). */
function endedUnconfirmed({ card, asksLead }: WorkItem): boolean {
	const wait = card ?? asksLead;
	return (wait?.failure ?? wait?.view.turnFailure)?.unconfirmed === true;
}

/** What the orange mark says, for a screen reader. */
function unreadText(item: WorkItem): string {
	const row = item.talk?.row;
	// A row that waits for an unconfirmed message asks the person nothing.
	if (!row || !waitsForPerson(row)) return item.card || deliveryUnconfirmed(item) ? t("work.waiting") : t("home.talks.asks");
	if ((row.asking ?? 0) > 0) return t("home.talks.asks");
	return row.unread === 1 ? t("home.talks.unread.one") : t("home.talks.unread.other", { n: row.unread });
}

/** The unread mark at the row's end: a dot, a number past one. */
function unreadMark(item: WorkItem): HTMLElement {
	const unread = item.talk?.row.unread ?? 0;
	const mark = element("span", unread > 1 ? "work-row__unread work-row__unread--count" : "work-row__unread");
	if (unread > 1) mark.textContent = String(unread);
	mark.setAttribute("role", "img");
	mark.setAttribute("aria-label", unreadText(item));
	return mark;
}

/** What a row says of an agent that isn't running or can't be reached, by
 * whether the person's message waits for it. */
const AWAY_WORDS = {
	notRunning: ["work.row.notRunning", "work.row.notRunningMessageWaits"],
	exitedUnexpectedly: ["home.needsYou.unexpectedExit", "work.row.unexpectedExitMessageWaits"],
	unreached: ["work.row.unreachable", "work.row.unreachableMessageWaits"],
} as const;

const awayWords = (away: RowAgentAway): string =>
	away.messageWaits && away.restingSinceMs !== undefined
		? t("work.row.restingMessageWaits")
		: t(AWAY_WORDS[away.kind][away.messageWaits ? 1 : 0]);

type Said =
	| { readonly working: HTMLElement; readonly namesState: true }
	| { readonly unfinished: readonly (string | Node)[]; readonly namesState: true }
	| {
			readonly text: string;
			readonly message?: boolean;
			readonly mono?: boolean;
			/** The words name the row's state, so its mark is not named again. */
			readonly namesState?: boolean;
	  }
	| readonly (string | Node)[];

/** The row's state already says which error it is: the usage limit that
 * stopped the agent, and when that resets (`rowStateWords`, #2170). */
function limitSaid(item: WorkItem, now: number): boolean {
	const resets = item.view?.agent?.limitResetsAtMs;
	return item.view?.need?.reason === "error" && resets !== undefined && resets > now;
}

/** What the row says: that its conversation's agent works now, in its
 * mark's word, while nothing waits for the person; else the conversation's
 * newest words, or how many files they brought with none, else what it
 * waits for; else, for an agent that ended, its mark's word, as the
 * desktop names that mark, since a row always says what happened; else what
 * its computer says the agent does. A computer that says none of them gets
 * the row without words. In place of the newest words, as the desktop's row
 * says it (#3407): that its agent isn't running, exited unexpectedly or
 * can't be reached, where that changes what the person should expect; and
 * that its turn failed (#4550) or was stopped (#4436). Where the row's state
 * words say why it stopped or that it goes on by itself, they stand alone.
 * Before those, that nobody knows whether it has the person's message (#4301). */
function said(item: WorkItem, away: RowAgentAway | undefined, now: number): Said | undefined {
	if (item.failedStart) return { text: startWords(item.failedStart), namesState: true };
	if (deliveryUnconfirmed(item)) return { text: t("work.conversations.deliveryUnconfirmed") };
	const unfinishedReplacesNotRunning =
		item.unfinished !== undefined &&
		!item.waits &&
		!item.card &&
		away?.kind === "notRunning" &&
		!away.messageWaits;
	if (away?.inPlace && !unfinishedReplacesNotRunning) return { text: awayWords(away), namesState: true };
	const stop = workItemStop(item, now);
	if ((stop === "limit" || stop === "stopped") && !limitSaid(item, now))
		return {
			text: endedUnconfirmed(item)
				? t("work.conversations.deliveryUnconfirmed")
				: failureRowText(item.view?.turnFailure, stop === "limit"),
			namesState: true,
		};
	if (stop) return undefined;
	if (item.view && (workItemWorks(item) || (!item.waits && item.view.compactingSinceMs !== undefined))) {
		if (
			item.view.compactingSinceMs !== undefined ||
			item.view.heavyTurnWait !== undefined ||
			item.view.workingSinceMs !== undefined ||
			item.view.progressUnconfirmed
		)
			return { working: workingWords(item.view, "list"), namesState: true };
		if (item.talk) return { text: t(AGENT_STATUS_MARK.working.labelKey) };
	}
	if (item.unfinished && !item.waits && !item.card) {
		return { unfinished: drawParts(unfinishedRowParts(item.unfinished)), namesState: true };
	}
	if (item.stopped) return { text: t("work.row.stopped"), namesState: true };
	const newest = workItemWords(item);
	if (newest !== undefined) return { text: newest, message: true };
	const files = item.talk?.row.newest.files ?? 0;
	if (files > 0) return { text: t(files === 1 ? "home.talks.files.one" : "home.talks.files.other", { n: files }) };
	if (item.card) return limitSaid(item, now) ? undefined : drawParts(waitParts(item.card));
	if (item.view && workRowState(item.view) === "exited")
		return { text: t(AGENT_STATUS_MARK.exited.labelKey), namesState: true };
	const detail = item.view?.detail;
	return detail ? { text: detail, mono: isMonoRowDetail(item.view?.detailSource) } : undefined;
}

/** The row's words line: what the agent's state says first, as the old row's
 * info line led with it (`rowStateWords`), then what the row says. */
function words(what: Said | undefined, state: readonly HTMLElement[]): HTMLElement | undefined {
	if (!what && state.length === 0) return undefined;
	const node = element("span", "work-row__words");
	if (state.length) {
		const lead = element("span", what ? "work-row__state work-row__state--leads" : "work-row__state");
		lead.append(...state);
		node.append(lead);
	}
	if (Array.isArray(what)) node.append(...what);
	else if (what && "working" in what) {
		node.classList.add("work-row__words--working");
		node.append(what.working);
	} else if (what && "unfinished" in what) {
		node.append(...what.unfinished);
	} else if (what && "text" in what) {
		node.append(what.text);
		if (what.message) withMessageLang(node, what.text);
		if (what.mono) node.classList.add("work-row__words--mono");
	}
	return node;
}

/** The way a press on the row goes, or none: an exited agent's row shows its
 * session's details. */
function press(item: WorkItem, actions: WorkRowsActions): (() => void) | undefined {
	if (item.failedStart) return () => actions.openFailedStart?.(item.key);
	const opens = workItemOpens(item);
	if (opens && "talk" in opens) {
		const openTalk = actions.openTalk;
		return openTalk && (() => openTalk(opens.talk));
	}
	if (opens) return () => actions.open(opens.source);
	const view = item.view;
	const info = actions.info;
	return view && item.card && waitExited(item.card) && info ? () => info(view.row) : undefined;
}

function renderRow(item: WorkItem, model: WorkRowsModel, actions: WorkRowsActions, under = false): HTMLElement {
	const view = item.view;
	const card = item.card;
	const account = view?.account;
	const label = account && element("bdi", "work-row__account", account.label ?? t("account.default"));
	const chatAnswers = model.chatAnswers ?? {};
	if (card && waitsInline(card) && waitShown(card, model.approvalAnswers, chatAnswers)) {
		const approval = waitsOnApproval(card);
		const head = element("div", "work-approval__head");
		head.append(lead({ ...item, waits: true }, false), element("span", "work-approval__agent", name(item)));
		head.append(
			element(
				"span",
				"work-approval__tag",
				t(approval ? "agents.status.approvalRequired" : "agents.status.awaitingInput"),
			),
		);
		const when = time(item, model.now);
		if (when) head.append(when);
		const request = approval
			? renderApprovalRow(card, model.approvalAnswers, actions, head, chatAnswers)
			: renderQuestionRow(card, model.approvalAnswers, actions, head, chatAnswers);
		if (label) head.after(label);
		return request;
	}
	const waits = item.waits;
	const item$ = element("li", waits ? "work-row work-row--waits" : "work-row");
	item$.dataset.work = item.key;
	if (
		workItemStop(item, model.now) ||
		(!item.talk && item.view?.need?.reason === "error")
	) {
		item$.classList.add("work-row--stopped");
	}
	const current = holdsConversation(item, model.current);
	if (current) item$.classList.add("work-row--current");
	// It stands under its lead, the row before it.
	if (under) item$.classList.add("work-row--under");
	const button = element("button", "work-row__open");
	button.type = "button";
	if (view) button.dataset.sessionId = view.row.sessionId;
	if (current) button.setAttribute("aria-current", "true");
	const opening = view !== undefined && view.row.sessionId === model.opening;
	const body = element("span", "work-row__body");
	const head = element("span", "work-row__head");
	head.append(element("span", "work-row__name", name(item)));
	// Where its words stay, or say that delivery was not confirmed, a screen
	// reader hears its state beside its name, as the desktop's row says it.
	const away = workItemAway(item);
	const lost = !item.failedStart && deliveryUnconfirmed(item);
	// Its words are read whole also where the row calls nobody, as a stopped
	// agent's does.
	if (lost) item$.classList.add("work-row--unconfirmed");
	if (away && (!away.inPlace || lost)) head.append(element("span", "work-row__spoken", `, ${awayWords(away)}`));
	// Nor do such words say that its turn failed.
	else if (lost && !endedUnconfirmed(item) && workItemStop(item, model.now) === "stopped" && !limitSaid(item, model.now))
		head.append(element("span", "work-row__spoken", `, ${failureRowText(view?.turnFailure, false)}`));
	const when = time(item, model.now);
	if (when) head.append(when);
	body.append(head);
	if (item.failedStart) {
		item$.classList.add("work-row--failed-start");
		if (item.failedStart.stage === "folder_not_trusted") item$.classList.add("work-row--folder-declined");
		body.append(element("span", "work-row__facts", startPlace(item.failedStart)));
	}
	const what = said(item, away, model.now);
	const showsUnfinished = what !== undefined && !Array.isArray(what) && "unfinished" in what;
	if (showsUnfinished) item$.classList.add("work-row--unfinished");
	const state = view ? rowStateWords(view, model.now, current, away?.messageWaits || item.stopped || showsUnfinished) : { fields: [], namesState: false };
	// Two rows of one name on two computers each say which, unless the time
	// already names the server.
	const where = model.shared?.has(name(item)) && !server(item) ? workItemComputer(item) : undefined;
	const fields = [
		...(where ? [element("span", "session-row__field", t("agents.row.runsOn", { location: where }))] : []),
		...state.fields,
	];
	// Keep the login outside the clamped preview. A long name may need
	// another line, even on a row that has a message or an unread mark.
	const status = label && view && !(what && "working" in what) && !showsUnfinished && !away && !item.card && !fields.length && !view.computerSilent
		? stateWords(workRowState(view), view)
		: undefined;
	if (status) fields.push(element("span", "session-row__field", status));
	if (label) {
		const facts = element("span", "work-row__facts");
		if (fields.length) {
			const first = element("span", "work-row__state work-row__state--leads");
			first.append(...fields);
			facts.append(first);
		}
		facts.append(label);
		body.append(facts);
	}
	const line = status && what && "text" in what && !what.message && what.text === status
		? undefined
		: words(what, label ? [] : fields);
	if (line || waits) {
		const sub = element("span", "work-row__sub");
		if (line) sub.append(line);
		if (waits && !item.failedStart) sub.append(unreadMark(item));
		body.append(sub);
	}
	const namesState =
		!!status || state.namesState || away !== undefined || (what !== undefined && "namesState" in what && what.namesState === true);
	button.append(lead(item, opening, namesState), body);
	const go = press(item, actions);
	if (go) button.addEventListener("click", () => {
		const current = actions.currentItem ? actions.currentItem(item) : item;
		if (current) press(current, actions)?.();
	});
	else button.disabled = true;
	const hold = actions.hold;
	if (view?.row.source.reachable && hold) bindPressHold(button, { pressing: actions.pressing, hold: (rect) => hold(view.row, rect) });
	else if (actions.pressing) bindPressHold(button, { pressing: actions.pressing });
	item$.append(button);
	return item$;
}

/** The rows as a list, named for where home keeps its place
 * (`homeScroll.ts`). */
function renderWorkRows(
	name: string,
	items: readonly WorkItem[],
	model: WorkRowsModel,
	actions: WorkRowsActions,
	under: ReadonlySet<string> = new Set(),
): HTMLElement {
	const list = element("ul", "work-rows");
	list.dataset.list = name;
	list.append(...items.map((item) => renderRow(item, model, actions, under.has(item.key))));
	return list;
}

/** A group's heading, which folds its rows, and the rows. Folded, the
 * heading says how many it holds. */
function renderGroup(group: WorkItemGroup, model: WorkRowsModel, actions: WorkRowsActions): HTMLElement[] {
	const finished = group.key === FINISHED_GROUP;
	const rows = renderWorkRows(group.key, finished ? [] : group.items, model, actions, group.under);
	const label = finished ? t("work.list.finished.label") : group.pinned ? t("spaces.pane.pinned") : (group.name ?? t("work.row.other"));
	const heading = element("button", "work-fold");
	heading.type = "button";
	heading.dataset.group = group.key;
	const draw = (folded: boolean): void => {
		heading.setAttribute("aria-expanded", String(!folded));
		heading.replaceChildren(
			glyph(iconChevronRight, 12, "work-fold__chevron"),
			groupHeading(label, folded ? group.items.length : undefined),
		);
		if (!folded && !rows.childElementCount)
			rows.append(...group.items.map((item) => renderRow(item, model, actions, group.under.has(item.key))));
		rows.hidden = folded;
	};
	// Keep departures from the default. Only Finished starts folded.
	draw((model.folded?.has(group.key) === true) !== finished);
	// In place: the rows around it stay where the person reads them.
	heading.addEventListener("click", () => {
		const folded = !rows.hidden;
		draw(folded);
		actions.fold?.(group.key, folded !== finished);
	});
	return [heading, rows];
}

/** The list as it rests: what waits on top, then each group under its
 * heading. One project and nothing pinned is a plain list. */
export function renderWorkList(model: WorkRowsModel, actions: WorkRowsActions): HTMLElement[] {
	const { top, groups } = model.list;
	const headed = groups.length > 1 || groups.some((group) => group.pinned || group.key === FINISHED_GROUP);
	if (!headed) {
		const [only] = groups;
		const items = [...top, ...(only?.items ?? [])];
		return items.length ? [renderWorkRows("rest", items, model, actions, only?.under)] : [];
	}
	return [
		...(top.length ? [renderWorkRows("top", top, model, actions)] : []),
		...groups.flatMap((group) => renderGroup(group, model, actions)),
	];
}

export interface WorkSearchActions {
	/** Search opened, closed, or took another scope: drawn anew. */
	readonly search: (search: WorkSearch | undefined) => void;
	/** The words typed changed: kept without a redraw, which would close the
	 * keyboard. */
	readonly typed: (search: WorkSearch) => void;
}

/** The bar at the list's top: the Search pill, or the open field and Cancel. */
export function renderSearchBar(search: WorkSearch | undefined, actions: WorkSearchActions, onType?: (query: string) => void): HTMLElement {
	const bar = element("header", "work-bar");
	if (!search) {
		const pill = element("button", "work-search");
		pill.type = "button";
		pill.append(glyph(iconSearch, 16, "work-search__icon"), element("span", "work-search__text", t("work.search")));
		pill.addEventListener("click", () => actions.search({ query: "" }));
		bar.append(pill);
		return bar;
	}
	const field = element("label", "work-search work-search--open");
	field.append(glyph(iconSearch, 16, "work-search__icon"));
	const input = element("input", "work-search__input");
	input.type = "search";
	input.maxLength = 80;
	input.enterKeyHint = "search";
	input.autocomplete = "off";
	input.spellcheck = false;
	input.placeholder = t("work.search");
	input.setAttribute("aria-label", t("work.search"));
	input.value = search.query;
	const clear = element("button", "work-search__clear");
	clear.type = "button";
	clear.setAttribute("aria-label", t("work.search.clear"));
	clear.append(glyph(iconX, 12));
	clear.hidden = search.query === "";
	let current = search;
	const type = (query: string) => {
		current = { ...current, query };
		clear.hidden = query === "";
		actions.typed(current);
		onType?.(query);
	};
	input.addEventListener("input", () => type(input.value));
	clear.addEventListener("click", () => {
		input.value = "";
		type("");
		input.focus();
	});
	field.append(input, clear);
	const cancel = element("button", "work-search__cancel", t("취소"));
	cancel.type = "button";
	cancel.addEventListener("click", () => actions.search(undefined));
	bar.append(field, cancel);
	return bar;
}

function sameScope(a: WorkScope | undefined, b: WorkScope | undefined): boolean {
	return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

/** The quick scopes under the open field: All, Waiting, Working, Pinned and
 * each computer. Waiting reads as the phone's "needs you" (`확인 필요`), not
 * as idle. */
export function renderScopes(
	list: WorkList,
	search: WorkSearch,
	actions: WorkSearchActions,
	queued: readonly PhoneQueuedEntry[] = [],
): HTMLElement {
	const counts = workScopes(list);
	const computers = [...counts.computers];
	for (const entry of queued) {
		if (entry.computer && !computers.includes(entry.computer)) {
			computers.push(entry.computer);
		}
	}
	const row = element("div", "work-scopes");
	row.setAttribute("role", "toolbar");
	row.setAttribute("aria-label", t("work.search.scopes"));
	const scopes: [WorkScope | undefined, string][] = [
		[undefined, t("work.scope.all")],
		[{ kind: "waiting" }, t("work.scope.waiting", { n: counts.waiting })],
		[{ kind: "working" }, t("work.scope.working", { n: counts.working })],
		[{ kind: "pinned" }, t("spaces.pane.pinned")],
		...computers.map((label): [WorkScope, string] => [{ kind: "computer", label }, label]),
	];
	for (const [scope, label] of scopes) {
		const on = sameScope(scope, search.scope);
		const chip = element("button", on ? "work-scope work-scope--on" : "work-scope", label);
		chip.type = "button";
		chip.setAttribute("aria-pressed", String(on));
		chip.addEventListener("click", () => actions.search({ query: search.query, ...(scope ? { scope } : {}) }));
		row.append(chip);
	}
	return row;
}

/** Each button opens the exact conversation and sequence that were read.
 * The project and computer stay visible even when agent names coincide. */
function messageRows(
	hits: WorkMatches["hits"],
	search: WorkSearch,
	model: WorkRowsModel,
	actions: WorkRowsActions,
): HTMLElement[] {
	const items = new Map(searchWork(model.list, { ...search, query: "" }).map((item) => [item.talk?.key, item]));
	const list = element("ul", "work-rows");
	list.dataset.list = "messages";
	const conversations = new Map<string, Set<string>>();
	const matches = hits.flatMap(({ talk, message }) => {
		const item = items.get(talk.key);
		if (!item && search.scope && search.scope.kind !== "computer") return [];
		const party = recentAgent(talk.row);
		const name = party?.name ?? party?.agentId ?? t("talk.agent");
		const where = [party?.project ?? item?.view?.projectName, talk.source.label].filter(Boolean).join(" · ");
		const label = JSON.stringify([name, where]);
		const alike = conversations.get(label) ?? new Set<string>();
		conversations.set(label, alike.add(talk.key));
		return [{ talk, message, name, where, alike, id: party?.agentId ?? talk.row.conversation }];
	});
	const short = shortIds(matches.map(({ id }) => id));
	for (const { talk, message, name, where, alike, id } of matches) {
		const button = element("button", "work-row__open work-match");
		button.type = "button";
		const body = element("span", "work-row__body");
		const head = element("span", "work-row__head");
		const when = element("time", "work-row__time", compactTime(message.createdAtMs, model.now));
		when.dateTime = new Date(message.createdAtMs).toISOString();
		head.append(element("span", "work-row__name", name), when);
		const excerpt = element("span", "work-match__excerpt");
		const [before = "", after = ""] =
			message.shownAs === "local" ? t("work.conversations.yours", { text: "\n" }).split("\n") : [];
		excerpt.append(before);
		for (const part of messageExcerpt(message.body, search.query))
			excerpt.append(part.match ? element("mark", undefined, part.text) : part.text);
		excerpt.append(after);
		const detail = alike.size > 1 ? `${where} · ${short(id)}` : where;
		body.append(head, excerpt, element("span", "work-row__facts", detail));
		button.append(body);
		if (actions.pressing) bindPressHold(button, { pressing: actions.pressing });
		button.addEventListener("click", () => actions.openTalk?.({ ...talk, match: message.seq }));
		const row = element("li", "work-row");
		row.append(button);
		list.append(row);
	}
	if (!list.childElementCount) return [];
	const heading = element("div", "work-heading");
	heading.append(groupHeading(t("work.search.messages"), list.childElementCount));
	return [heading, list];
}

/** What Search finds, under a heading that says how many. */
export function renderSearchResults(
	search: WorkSearch,
	model: WorkRowsModel,
	actions: WorkRowsActions,
	messages?: WorkMatches,
	queued: readonly PhoneQueuedEntry[] = [],
): HTMLElement[] {
	const found = searchWork(model.list, search);
	const foundQueue = queued.filter((entry) => phoneQueueMatchesSearch(entry, search));
	const heading = element("div", "work-heading");
	const typed = search.query.trim() !== "";
	const rowsOnly = typed && !messages;
	heading.append(
		groupHeading(
			rowsOnly
				? t(found.length === 1 ? "work.search.matches.one" : "work.search.matches.other", { n: found.length })
				: t("work.search.rows"),
			rowsOnly ? undefined : found.length,
		),
	);
	const rows = [
		...renderWorkQueueSearchSection(foundQueue, model.now, (key) => actions.openQueued?.(key)),
		...(found.length ? [heading, renderWorkRows("found", found, model, actions)] : []),
	];
	const matches = messages?.hits.length ? messageRows(messages.hits, search, model, actions) : [];
	rows.push(...matches);
	if (!rows.length && !messages?.pending) {
		if (typed && messages) rows.push(element("p", "work-search__none", t("work.conversations.noMatches")));
		else rows.push(heading, element("p", "work-search__none", t("work.search.none")));
	}
	const status = (words: string) => {
		const line = element("p", "work-search__none", words);
		line.setAttribute("role", "status");
		rows.push(line);
	};
	if (messages?.pending) status(t("work.search.searching"));
	if (matches.length > 0 && messages?.more) status(t("work.search.more"));
	for (const { computer, why } of messages?.missed ?? []) status(t(`work.search.${why}`, { computer }));
	return rows;
}

export interface WorkFootModel {
	/** The computers sheet's rows, how many of them answer now, and the name
	 *  of what doesn't when it is one thing (`footComputers`). */
	readonly computers: { readonly paired: number; readonly connected: number; readonly away?: string };
}

export interface WorkFootActions {
	readonly settings: () => void;
	/** The computers sheet: which answer now, and pairing or adding one. */
	readonly computers: () => void;
	/** New: a new agent and its first note. */
	readonly startNew: () => void;
}

/** What the foot says of the computers: how many answer of those paired. */
function computersText({ paired, connected, away }: WorkFootModel["computers"]): (Node | string)[] {
	if (connected === 0) return [t("work.foot.noComputer")];
	if (away !== undefined) return awayParts(away);
	if (connected < paired) return [t("work.foot.someComputers", { n: connected, of: paired })];
	return [connected === 1 ? t("work.foot.computers.one") : t("work.foot.computers.other", { n: connected })];
}

/** "Can't reach {name}": the name and the words around it each stay whole,
 * so the line breaks only between them, and a name longer than the line
 * breaks inside itself rather than being cut. */
function awayParts(name: string): (Node | string)[] {
	return partsAround("work.foot.cantReach", "name", name).flatMap((part) => {
		if (part.whole) return drawParts([part]);
		const words = part.text.trim();
		const lead = part.text.startsWith(words) ? "" : " ";
		const tail = part.text.endsWith(words) ? "" : " ";
		return [lead, element("span", "work-foot__words", words), tail].filter((each) => each !== "");
	});
}

/** Green while all answer, amber while some don't, grey while none does. */
function computersDot({ paired, connected }: WorkFootModel["computers"]): string {
	if (connected === 0) return "work-foot__dot";
	return connected < paired ? "work-foot__dot work-foot__dot--away" : "work-foot__dot work-foot__dot--on";
}

/** The foot under the thumb: Settings, the connected computers, and +. Each
 * does what it says: the computers entry is where one is paired or added. */
export function renderWorkFoot(model: WorkFootModel, actions: WorkFootActions): HTMLElement {
	const foot = element("footer", "work-foot");
	const settings = element("button", "work-foot__settings");
	settings.type = "button";
	settings.setAttribute("aria-label", t("설정"));
	settings.append(glyph(iconSettings, 18));
	settings.addEventListener("click", actions.settings);
	const computers = element("button", "work-foot__computers");
	computers.type = "button";
	const count = element("span", "work-foot__count");
	count.append(...computersText(model.computers));
	computers.append(element("span", computersDot(model.computers)), count);
	computers.addEventListener("click", actions.computers);
	const add = element("button", "work-foot__add");
	add.type = "button";
	// Its only name: the glyph says no word.
	add.setAttribute("aria-label", t("새로 만들기"));
	add.append(glyph(iconPlus, 20));
	add.addEventListener("click", actions.startNew);
	foot.append(settings, computers, add);
	return foot;
}
