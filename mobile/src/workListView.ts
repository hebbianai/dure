/**
 * The Work list's parts (#3089): Search with its quick scopes at the top, a
 * row per conversation, an approval answered in its row, and the foot with
 * Settings, the connected computers and +. What the rows are and their order
 * is `workList.ts`; the screen around them is `censusView.ts`.
 */

import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import { isMonoRowDetail } from "@/lib/spaces/rowInfoLine";
import { waitsForPerson } from "@/lib/team/recentConversations";
import type { UnifiedRow } from "./allSessions";
import iconMessage from "./assets/icon-message-square.svg";
import iconPlus from "./assets/icon-plus-lg.svg";
import iconSearch from "./assets/icon-search.svg";
import iconSettings from "./assets/icon-settings.svg";
import iconX from "./assets/icon-x.svg";
import type { ApprovalAnswer } from "./chat";
import { agentDot, element, glyph, groupHeading, loader, withMessageLang } from "./dom";
import { homeRowDisplayState } from "./homeProjection";
import { rowStateWords } from "./homeSessionRow";
import { t } from "./i18n";
import { bindPressHold } from "./pressHold";
import { providerGlyph } from "./providerGlyph";
import { isServer } from "./personalPlaces";
import { compactTime } from "./relativeTime";
import type { MenuAnchor } from "./sessionRowMenuPlacement";
import type { LastConversation } from "./lastConversation";
import { drawParts } from "./textParts";
import {
	searchWork,
	type WorkItem,
	workItemComputer,
	workItemName,
	workItemOpens,
	workItemWords,
	type WorkList,
	type WorkScope,
	type WorkSearch,
	workScopes,
} from "./workList";
import {
	renderApprovalRow,
	type WaitActions,
	waitExited,
	waitParts,
	waitShown,
	waitsOnApproval,
} from "./workWaits";
import "./workList.css";

export interface WorkRowsModel {
	readonly list: WorkList;
	readonly now: number;
	/** This phone's answers to the rows' approvals, by `needsYouKey`. */
	readonly approvalAnswers: Readonly<Record<string, ApprovalAnswer>>;
	/** The session this phone is attaching to, whose row shows the loader. */
	readonly opening?: string;
	/** The conversation the list stands over, which its row shows open. */
	readonly current?: CurrentConversation;
	/** Names rows on several computers share (`namesOnSeveralComputers`). */
	readonly shared?: ReadonlySet<string>;
}

/** The conversation open under the list (`lastConversation.ts`). */
export type CurrentConversation = LastConversation;

export interface WorkRowsActions extends WaitActions {
	readonly openTalk?: (talk: NonNullable<WorkItem["talk"]>) => void;
	/** A row was held: its menu stands over everything (`app.ts`). */
	readonly hold?: (row: UnifiedRow, anchor: MenuAnchor) => void;
}

function isCurrent(item: WorkItem, current: CurrentConversation | undefined): boolean {
	if (!current) return false;
	if ("talk" in current) return item.talk?.key === current.talk;
	const source = item.view?.row.source;
	return (
		source?.kind === "hub" &&
		source.hubId === current.hubId &&
		item.view?.row.sessionId === current.sessionId
	);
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
		view ? providerGlyph(view.provider ?? view.row.source.session.provider_id) : glyph(iconMessage, 16),
	);
	const state = view && !item.waits ? homeRowDisplayState(view) : undefined;
	if (state && AGENT_STATUS_MARK[state].onGlyph) {
		// Where the row's words name the state, the mark is not named again.
		const badge = agentDot(state, { decorative: namesState });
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

/** What the orange mark says, for a screen reader. */
function unreadText(item: WorkItem): string {
	const row = item.talk?.row;
	if (!row || !waitsForPerson(row)) return item.card ? t("work.waiting") : t("home.talks.asks");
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

/** What the row says: its conversation's newest words, or how many files
 * they brought with none, else what it waits for, else what its computer
 * says the agent does. A computer that says none of them gets the row
 * without words. */
function said(
	item: WorkItem,
): { readonly text: string; readonly message?: boolean; readonly mono?: boolean } | readonly (string | Node)[] | undefined {
	const newest = workItemWords(item);
	if (newest !== undefined) return { text: newest, message: true };
	const files = item.talk?.row.newest.files ?? 0;
	if (files > 0) return { text: t(files === 1 ? "home.talks.files.one" : "home.talks.files.other", { n: files }) };
	if (item.card) return drawParts(waitParts(item.card));
	const detail = item.view?.detail;
	return detail ? { text: detail, mono: isMonoRowDetail(item.view?.detailSource) } : undefined;
}

/** The row's words line: what the agent's state says first, as the old row's
 * info line led with it (`rowStateWords`), then what the row says. */
function words(item: WorkItem, state: readonly HTMLElement[]): HTMLElement | undefined {
	const what = said(item);
	if (!what && state.length === 0) return undefined;
	const node = element("span", "work-row__words");
	if (state.length) {
		const lead = element("span", "work-row__state");
		lead.append(...state);
		node.append(lead);
	}
	if (Array.isArray(what)) node.append(...what);
	else if (what && "text" in what) {
		node.append(what.text);
		if (what.message) withMessageLang(node, what.text);
		if (what.mono) node.classList.add("work-row__words--mono");
	}
	return node;
}

/** The way a press on the row goes, or none: an exited agent's row shows its
 * session's details. */
function press(item: WorkItem, actions: WorkRowsActions): (() => void) | undefined {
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

function renderRow(item: WorkItem, model: WorkRowsModel, actions: WorkRowsActions): HTMLElement {
	const view = item.view;
	const card = item.card;
	if (card && waitsOnApproval(card) && waitShown(card, model.approvalAnswers)) {
		const head = element("div", "work-approval__head");
		head.append(lead({ ...item, waits: true }, false), element("span", "work-approval__agent", name(item)));
		head.append(element("span", "work-approval__tag", t("agents.status.approvalRequired")));
		const when = time(item, model.now);
		if (when) head.append(when);
		return renderApprovalRow(card, model.approvalAnswers, actions, head);
	}
	const waits = item.waits;
	const item$ = element("li", waits ? "work-row work-row--waits" : "work-row");
	item$.dataset.work = item.key;
	const current = isCurrent(item, model.current);
	if (current) item$.classList.add("work-row--current");
	const button = element("button", "work-row__open");
	button.type = "button";
	if (view) button.dataset.sessionId = view.row.sessionId;
	if (current) button.setAttribute("aria-current", "true");
	const opening = view !== undefined && view.row.sessionId === model.opening;
	const body = element("span", "work-row__body");
	const head = element("span", "work-row__head");
	head.append(element("span", "work-row__name", name(item)));
	const when = time(item, model.now);
	if (when) head.append(when);
	body.append(head);
	const state = view ? rowStateWords(view, model.now, current) : { fields: [], namesState: false };
	// Two rows of one name on two computers each say which, unless the time
	// already names the server.
	const where = model.shared?.has(name(item)) && !server(item) ? workItemComputer(item) : undefined;
	const line = words(item, [
		...(where ? [element("span", "session-row__field", t("agents.row.runsOn", { location: where }))] : []),
		...state.fields,
	]);
	if (line || waits) {
		const sub = element("span", "work-row__sub");
		if (line) sub.append(line);
		if (waits) sub.append(unreadMark(item));
		body.append(sub);
	}
	button.append(lead(item, opening, state.namesState), body);
	const go = press(item, actions);
	if (go) button.addEventListener("click", go);
	else button.disabled = true;
	const hold = actions.hold;
	if (view?.row.source.reachable && hold) bindPressHold(button, { hold: (rect) => hold(view.row, rect) });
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
): HTMLElement {
	const list = element("ul", "work-rows");
	list.dataset.list = name;
	list.append(...items.map((item) => renderRow(item, model, actions)));
	return list;
}

/** The list as it rests: the pins under their heading, a rule, then the
 * rest. */
export function renderWorkList(model: WorkRowsModel, actions: WorkRowsActions): HTMLElement[] {
	const { pinned, rest } = model.list;
	const parts: HTMLElement[] = [];
	if (pinned.length) {
		const heading = element("div", "work-heading");
		heading.append(groupHeading(t("spaces.pane.pinned")));
		parts.push(heading, renderWorkRows("pinned", pinned, model, actions));
		if (rest.length) parts.push(element("hr", "work-divider"));
	}
	if (rest.length) parts.push(renderWorkRows("rest", rest, model, actions));
	return parts;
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
export function renderScopes(list: WorkList, search: WorkSearch, actions: WorkSearchActions): HTMLElement {
	const counts = workScopes(list);
	const row = element("div", "work-scopes");
	row.setAttribute("role", "toolbar");
	row.setAttribute("aria-label", t("work.search.scopes"));
	const scopes: [WorkScope | undefined, string][] = [
		[undefined, t("work.scope.all")],
		[{ kind: "waiting" }, t("work.scope.waiting", { n: counts.waiting })],
		[{ kind: "working" }, t("work.scope.working", { n: counts.working })],
		[{ kind: "pinned" }, t("spaces.pane.pinned")],
		...counts.computers.map((label): [WorkScope, string] => [{ kind: "computer", label }, label]),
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

/** What Search finds, under a heading that says how many. */
export function renderSearchResults(
	search: WorkSearch,
	model: WorkRowsModel,
	actions: WorkRowsActions,
): HTMLElement[] {
	const found = searchWork(model.list, search);
	const heading = element("div", "work-heading");
	const typed = search.query.trim() !== "";
	heading.append(
		groupHeading(
			typed
				? t(found.length === 1 ? "work.search.matches.one" : "work.search.matches.other", { n: found.length })
				: t("work.search.rows"),
			typed ? undefined : found.length,
		),
	);
	if (found.length === 0) return [heading, element("p", "work-search__none", t("work.search.none"))];
	return [heading, renderWorkRows("found", found, model, actions)];
}

export interface WorkFootModel {
	/** The paired computers, and how many of them answer now. */
	readonly computers: { readonly paired: number; readonly connected: number };
}

export interface WorkFootActions {
	readonly settings: () => void;
	/** The add sheet: a new agent, or an SSH server. */
	readonly add: () => void;
}

/** What the foot says of the computers: how many answer of those paired. */
function computersText({ paired, connected }: WorkFootModel["computers"]): string {
	if (connected === 0) return t("work.foot.noComputer");
	if (connected < paired) return t("work.foot.someComputers", { n: connected, of: paired });
	return connected === 1 ? t("work.foot.computers.one") : t("work.foot.computers.other", { n: connected });
}

/** The foot under the thumb: Settings with the connected computers, and +. */
export function renderWorkFoot(model: WorkFootModel, actions: WorkFootActions): HTMLElement {
	const foot = element("footer", "work-foot");
	const settings = element("button", "work-foot__settings");
	settings.type = "button";
	const mark = element("span", "work-foot__mark");
	mark.append(glyph(iconSettings, 18));
	const words = element("span", "work-foot__words");
	const status = element("span", "work-foot__status");
	const all = model.computers.connected > 0 && model.computers.connected === model.computers.paired;
	status.append(
		element("span", all ? "work-foot__dot work-foot__dot--on" : "work-foot__dot"),
		element("span", "work-foot__computers", computersText(model.computers)),
	);
	words.append(element("span", "work-foot__label", t("설정")), status);
	settings.append(mark, words);
	settings.addEventListener("click", actions.settings);
	const add = element("button", "work-foot__add");
	add.type = "button";
	// Its only name: the glyph says no word.
	add.setAttribute("aria-label", t("새로 만들기"));
	add.append(glyph(iconPlus, 20));
	add.addEventListener("click", actions.add);
	foot.append(settings, add);
	return foot;
}
