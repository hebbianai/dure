/**
 * A message or request from another agent (#3089, #5304), under the open
 * conversation's header. A tap opens its Work row. A swipe up or a tap on
 * the grip puts it away, and the back's count (`listBack.ts`) still counts
 * it. What waits for the person wears amber and stays until answered or
 * dismissed. Plain messages go away by themselves after a while.
 *
 * Only changes heard while the app is in front show (`nextIncoming`). What came
 * while it was away showed as a push already, and the first read only says
 * where things stand: a card for either would repeat what the person saw.
 */

import { type RecentListRow, recentAgent } from "@/lib/team/recentConversations";
import type { SessionSource, UnifiedSource } from "./allSessions";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconMessage from "./assets/icon-message-square.svg";
import { element, glyph, withMessageLang } from "./dom";
import type { NeedsYouCard } from "./homeProjection";
import { accountId } from "./hostAccounts";
import { t } from "./i18n";
import type { HubProbeSession } from "./ipc";
import { holdsConversation, type LastConversation } from "./lastConversation";
import { type PersonalTalk, talkAgent } from "./personalCommands";
import { agentPlace } from "./personalPlaces";
import { providerGlyph } from "./providerGlyph";
import { compactTime } from "./relativeTime";
import { drawParts } from "./textParts";
import { type WorkItem, workItemName, workItemOpens, workItemWords } from "./workList";
import type { WorkRowsModel } from "./workListView";
import { requestIdOf, waitParts, waitShown } from "./workWaits";
import "./incomingBanner.css";

/** How far up a drag puts the card away. */
const DISMISS_PX = 24;
/** How long a plain message's card stays before it puts itself away. */
export const PLAIN_CARD_MS = 6_000;

/** Work also counts plain unread messages. Only questions and requests stay. */
export function incomingWaits(item: WorkItem): boolean {
	return item.waits && ((item.talk?.row.asking ?? 0) > 0 || item.card !== undefined);
}

type OpenAgent = (LastConversation | { serverId: string; sessionId: string }) & { agentId?: string; place?: string };

/** A conversation can stay open while its row disappears or gets another session. */
export function incomingOpen(screen: {
	kind: string;
	talk?: PersonalTalk;
	source?: SessionSource;
	session?: Pick<HubProbeSession, "session_id" | "presentation">;
}): OpenAgent | undefined {
	const { talk, source, session } = screen;
	if (talk) return { talk: talk.key, place: talk.source.id, agentId: talkAgent(talk.row)?.agentId };
	if (!source || !session) return undefined;
	const sessionId = session.session_id;
	if (source.kind === "ssh") return { serverId: source.id, sessionId, place: source.holder?.hubId };
	return { hubId: source.id, sessionId, place: source.place, agentId: session.presentation?.agentId };
}

function isOpen({ talk, view }: WorkItem, open: OpenAgent | undefined): boolean {
	if (!open) return false;
	if ("serverId" in open) {
		const row = view?.row;
		if (row?.source.kind === "ssh" && row.source.serverId === open.serverId && row.sessionId === open.sessionId) return true;
	} else if (holdsConversation({ talk, view }, open)) return true;
	const place = open.place ?? ("hubId" in open ? open.hubId : undefined);
	if (!place) return false;
	const matches = (id?: string) => !!id && (id === open.agentId || ("sessionId" in open && id === open.sessionId));
	const here = accountId(place, view?.pairings);
	return (!!view && agentPlace(view.row.source) === here && (matches(view.agentId) || matches(view.row.sessionId))) ||
		(!!talk && accountId(talk.source.id, view?.pairings) === here && matches(recentAgent(talk.row)?.agentId));
}

/** Keep the last request through a missing or unreachable row. A Chat timeline
 * can supply its ID after the catalog already told us when it stopped. */
interface HeardWait {
	readonly epoch: string;
	readonly id?: string;
	readonly at?: number;
	readonly active: boolean;
	/** Only two reachable reads in the same foreground can date an untimed change. */
	readonly foreground?: number;
}

/** Even a request the phone cannot answer inline can carry an attention ID. */
function requestId(card: NeedsYouCard): string | undefined {
	const id = requestIdOf(card);
	const { source } = card.view.row;
	if (id !== undefined || source.kind !== "hub") return id;
	const presentation = source.session.presentation;
	if (card.status.kind === "approval") return presentation?.approval?.attentionId;
	if (card.status.kind === "input") return presentation?.question?.attentionId;
	return undefined;
}

function sameWait(last: HeardWait, id: string | undefined, at: number | undefined): boolean {
	if (id !== undefined && last.id !== undefined) return id === last.id;
	if (at !== undefined && last.at !== undefined) return at === last.at;
	return last.active;
}

/** Message sequences by conversation, and the last wait by Work row. */
export type Heard = ReadonlyMap<string, number | HeardWait>;

function hearWait(item: WorkItem, heard: Heard | undefined, now: Map<string, number | HeardWait>, since: number): boolean {
	const { card, view } = item;
	if (!view) return false;
	const key = `wait\n${view.row.key}`;
	const entry = heard?.get(key);
	const last = typeof entry === "number" ? undefined : entry;
	if (!view.row.source.reachable) {
		if (last) now.set(key, { ...last, foreground: undefined });
		return false;
	}
	const epoch = view.row.source.session.terminal_epoch;
	const prior = last?.epoch === epoch ? last : undefined;
	if (!card || !item.waits) {
		now.set(key, { ...prior, epoch, active: false, foreground: since });
		return false;
	}
	const at = view.need?.sinceMs;
	const id = requestId(card);
	const same = prior && sameWait(prior, id, at) ? prior : undefined;
	now.set(key, { epoch, id: id ?? same?.id, at: at ?? same?.at, active: true, foreground: since });
	if (heard === undefined || same) return false;
	// The start is the computer's clock, which may run behind the phone's. This
	// foreground's own last read, of no wait or of another request, needs no clock.
	const watched = last?.foreground === since;
	if (at === undefined) return watched;
	return at >= since || (watched && (!last.active || (id !== undefined && last.id !== undefined)));
}

function incomingTime(item: WorkItem): number | undefined {
	return item.card ? item.view?.need?.sinceMs : item.talk?.row.newest.atMs;
}

function takesPrecedence(item: WorkItem, previous: WorkItem): boolean {
	if (incomingWaits(item) !== incomingWaits(previous)) return incomingWaits(item);
	const at = incomingTime(item);
	const before = incomingTime(previous);
	return at === undefined || before === undefined || at >= before;
}

/** Work joins the catalog and inbox. Either half may arrive first. */
function sameRow(a: WorkItem, b: WorkItem): boolean {
	return a.key === b.key || (!!a.talk && a.talk.key === b.talk?.key) || (!!a.view && a.view.row.key === b.view?.row.key);
}

/**
 * Record every arrival, even one hidden by the open agent or a newer wait.
 * The first read says where things stand. A request and its message count
 * once, even when the inbox and the catalog answer in different orders.
 */
export function nextIncoming(
	heard: Heard | undefined,
	items: readonly WorkItem[],
	open: OpenAgent | undefined,
	since: number,
): { readonly heard: Heard; readonly incoming?: WorkItem } {
	const now = new Map(heard);
	let incoming: WorkItem | undefined;
	for (const item of items) {
		const requested = hearWait(item, heard, now, since);
		const { talk } = item;
		let message = false;
		if (talk) {
			const { seq, atMs } = talk.row.newest;
			const previous = heard?.get(talk.key);
			now.set(talk.key, seq);
			message = heard !== undefined && seq > (typeof previous === "number" ? previous : -1) && talk.row.unread > 0 && atMs >= since;
		}
		const came = item.card ? requested : message;
		if (!came || isOpen(item, open)) continue;
		if (!incoming || takesPrecedence(item, incoming)) incoming = item;
	}
	return incoming ? { heard: now, incoming } : { heard: now };
}

export interface IncomingActions {
	readonly open: () => void;
	readonly dismiss: () => void;
}

/** The card: the row's mark, its agent, when, and the message's words. */
export function renderIncoming(item: WorkItem, now: number, actions: IncomingActions, entering = false): HTMLElement {
	const holder = element("div", "incoming");
	const card = element("div", "incoming__card");
	if (entering) card.classList.add("incoming__card--entering");
	const open = element("button", "incoming__open");
	open.type = "button";
	fillIncoming(card, open, item, now);
	open.addEventListener("click", actions.open);
	const grip = element("button", "incoming__grip");
	grip.type = "button";
	grip.setAttribute("aria-label", t("work.incoming.dismiss"));
	grip.addEventListener("click", actions.dismiss);
	card.append(open, grip);
	swipeUpDismisses(card, actions.dismiss);
	holder.append(card);
	return holder;
}

/** The resume menu came from the terminal, so the last message predates its question. */
function incomingMessage(item: WorkItem): string | undefined {
	return item.card?.resumeChoice ? undefined : workItemWords(item);
}

function fillIncoming(card: HTMLElement, open: HTMLElement, item: WorkItem, now: number): void {
	card.classList.toggle("incoming__card--waits", incomingWaits(item));
	const view = item.view;
	const lead = element("span", "work-row__lead incoming__lead");
	lead.append(view ? providerGlyph(view.provider ?? view.row.source.session.provider_id) : glyph(iconMessage, 16));
	const body = element("span", "incoming__body");
	const top = element("span", "incoming__top");
	top.append(element("span", "incoming__name", workItemName(item) ?? t("talk.agent")));
	const at = incomingTime(item);
	if (at !== undefined) top.append(element("span", "incoming__time", compactTime(at, now)));
	body.append(top);
	const text = incomingMessage(item);
	if (text !== undefined) {
		const words = element("span", "incoming__words", text);
		withMessageLang(words, text);
		body.append(words);
	} else if (item.card) {
		const words = element("span", "incoming__words");
		if (item.card.resumeChoice) words.classList.add("incoming__words--resume");
		words.append(...drawParts(waitParts(item.card)));
		body.append(words);
	}
	open.replaceChildren(lead, body, glyph(iconChevronRight, 16));
}

/** The card follows a finger up, and goes once the finger went far enough. */
function swipeUpDismisses(card: HTMLElement, dismiss: () => void): void {
	let start: number | undefined;
	let dy = 0;
	const settle = () => {
		start = undefined;
		card.style.transform = "";
	};
	card.addEventListener(
		"touchstart",
		(event) => {
			const touch = event.touches[0];
			start = event.touches.length === 1 && touch ? touch.clientY : undefined;
			dy = 0;
		},
		{ passive: true },
	);
	card.addEventListener(
		"touchmove",
		(event) => {
			const touch = event.touches[0];
			if (start === undefined || !touch) return;
			dy = Math.min(0, touch.clientY - start);
			card.style.transform = dy < 0 ? `translateY(${dy}px)` : "";
		},
		{ passive: true },
	);
	card.addEventListener(
		"touchend",
		() => {
			const away = start !== undefined && dy <= -DISMISS_PX;
			settle();
			if (away) dismiss();
		},
		{ passive: true },
	);
	card.addEventListener("touchcancel", settle, { passive: true });
}

export interface IncomingBanner {
	/** Work changed, in the catalog or the inbox. */
	heard(): void;
	/** The screen was drawn again: the card goes back under its header. */
	place(): void;
	dispose(): void;
}

/** Keeps what was heard and the card shown, for the app's screen in `root`. */
export function createIncomingBanner(options: {
	readonly root: ParentNode;
	/** Every row of the Work list now. */
	readonly items: () => readonly WorkItem[];
	/** The conversation on screen as the list names it, if one is. */
	readonly open: () => OpenAgent | undefined;
	/** Names the conversation on screen, of a computer or of an SSH host,
	 * while it shows alone: none over the list, or beside it. */
	readonly over: () => string | undefined;
	readonly openTalk: (talk: RecentListRow) => void;
	readonly openSession: (source: UnifiedSource) => void;
	readonly answers?: () => Pick<WorkRowsModel, "approvalAnswers" | "chatAnswers">;
}): IncomingBanner {
	let heard: Heard | undefined;
	let since = Date.now();
	/** The card, and the conversation it was shown over: it goes as that does. */
	let shown: { item: WorkItem; readonly over: string } | undefined;
	/** Puts a plain card away once it was up for `PLAIN_CARD_MS`. */
	let leaving: ReturnType<typeof setTimeout> | undefined;
	// Said once as a card comes. The card itself is drawn again with the screen,
	// and a live region drawn again would be said again, or not at all.
	const said = element("div", "incoming__said");
	said.setAttribute("aria-live", "polite");
	document.body.append(said);
	const take = () => {
		shown = undefined;
		clearTimeout(leaving);
		leaving = undefined;
		options.root.querySelector(".incoming")?.remove();
	};
	const openRow = () => {
		const target = shown && workItemOpens(shown.item);
		if (!target) return;
		take();
		if ("talk" in target) options.openTalk(target.talk);
		else options.openSession(target.source);
	};
	const place = (entering = false) => {
		options.root.querySelector(".incoming")?.remove();
		const over = options.over();
		if (!shown || over === undefined || over !== shown.over) {
			if (shown) take();
			return;
		}
		const { item } = shown;
		const header = options.root.querySelector(".session > .session__header");
		header?.after(renderIncoming(item, Date.now(), { open: openRow, dismiss: take }, entering));
	};
	// Follow a request even after its words are read. Once answered, it goes
	// even if its words are still unread. A new request gets its own entrance.
	const refresh = (current: WorkItem | undefined, incoming: WorkItem | undefined) => {
		if (!shown || !current) return take();
		const previous = shown.item;
		if (!current.card || !current.waits) {
			if (previous.card || !current.talk?.row.unread || (incomingWaits(previous) && !incomingWaits(current))) take();
			return;
		}
		if (previous.card && current === incoming) return take();
		// Upgrade a plain card or fill in the wait's words in place, silently.
		clearTimeout(leaving);
		shown.item = current;
		const card = options.root.querySelector<HTMLElement>(".incoming__card");
		const button = card?.querySelector<HTMLElement>(".incoming__open");
		if (card && button) fillIncoming(card, button, current, Date.now());
	};
	// What came while the app was away showed as a push: only what comes once
	// it is in front again shows here.
	const visibility = () => {
		if (document.visibilityState === "visible") since = Date.now();
		else take();
	};
	document.addEventListener("visibilitychange", visibility);
	return {
		heard: () => {
			const answers = options.answers?.();
			const items = options.items().filter(({ card }) => !card || waitShown(card, answers?.approvalAnswers ?? {}, answers?.chatAnswers));
			const open = options.open();
			const next = nextIncoming(heard, items, open, since);
			heard = next.heard;
			const over = options.over();
			if (shown && shown.over !== over) take();
			const item = next.incoming;
			const previous = shown?.item;
			if (previous) {
				const current = items.find((row) => sameRow(row, previous));
				if (current && isOpen(current, open)) take();
				else refresh(current, item);
			}
			if (!item || shown?.item === item || document.visibilityState === "hidden" || over === undefined) return;
			if (shown && incomingWaits(shown.item) && !takesPrecedence(item, shown.item)) return;
			clearTimeout(leaving);
			shown = { item, over };
			leaving = incomingWaits(item) ? undefined : setTimeout(take, PLAIN_CARD_MS);
			place(true);
			const text = incomingMessage(item) ?? (item.card && waitParts(item.card).map((part) => part.text).join(""));
			said.textContent = [workItemName(item) ?? t("talk.agent"), text].filter(Boolean).join(": ");
		},
		place: () => place(),
		dispose: () => {
			document.removeEventListener("visibilitychange", visibility);
			take();
			said.remove();
		},
	};
}
