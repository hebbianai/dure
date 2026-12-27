/**
 * A message from another conversation, over the one open (#3089): an opaque
 * card under the conversation's header. A tap opens the conversation it came
 * from; a swipe up, or a tap on its grip, puts it away, and the back's count
 * (`listBack.ts`) still counts it. A message that waits for the person, a
 * question or an approval, wears the waiting amber and stays until then; a
 * plain one goes by itself after a while, as a phone's own banner does.
 *
 * Only words heard while the app is in front show (`nextIncoming`). What came
 * while it was away showed as a push already, and the first read only says
 * where things stand: a card for either would repeat what the person saw.
 */

import type { RecentListRow } from "@/lib/team/recentConversations";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import iconMessage from "./assets/icon-message-square.svg";
import { element, glyph, withMessageLang } from "./dom";
import { t } from "./i18n";
import { holdsConversation, type LastConversation } from "./lastConversation";
import { providerGlyph } from "./providerGlyph";
import { compactTime } from "./relativeTime";
import { type WorkItem, workItemName, workItemWords } from "./workList";
import "./incomingBanner.css";

/** How far up a drag puts the card away. */
const DISMISS_PX = 24;
/** How long a plain message's card stays before it puts itself away. */
export const PLAIN_CARD_MS = 6_000;

/** Whether the card's message waits for the person: it asks a question, or
 * its agent waits on an approval. Any other message is plain. */
export function incomingWaits(item: WorkItem): boolean {
	return (item.talk?.row.asking ?? 0) > 0 || item.card !== undefined;
}

/** The newest message the phone heard of each conversation, by its key. */
export type Heard = ReadonlyMap<string, number>;

/**
 * What `items` say against what was `heard`: each conversation's newest
 * message now, and the latest that came since the app came to the front
 * (`since`), is not read, and is not the conversation `open`. With nothing
 * heard yet nothing came: the first read says where things stand.
 */
export function nextIncoming(
	heard: Heard | undefined,
	items: readonly WorkItem[],
	open: LastConversation | undefined,
	since: number,
): { readonly heard: Heard; readonly incoming?: WorkItem } {
	const now = new Map<string, number>();
	let incoming: WorkItem | undefined;
	for (const item of items) {
		const talk = item.talk;
		if (!talk) continue;
		const { seq, atMs } = talk.row.newest;
		now.set(talk.key, seq);
		const came = heard !== undefined && seq > (heard.get(talk.key) ?? -1) && talk.row.unread > 0 && atMs >= since;
		if (came && !holdsConversation(item, open) && atMs >= (incoming?.talk?.row.newest.atMs ?? 0)) incoming = item;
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
	if (incomingWaits(item)) card.classList.add("incoming__card--waits");
	const open = element("button", "incoming__open");
	open.type = "button";
	const view = item.view;
	const lead = element("span", "work-row__lead incoming__lead");
	lead.append(view ? providerGlyph(view.provider ?? view.row.source.session.provider_id) : glyph(iconMessage, 16));
	const body = element("span", "incoming__body");
	const top = element("span", "incoming__top");
	top.append(element("span", "incoming__name", workItemName(item) ?? t("talk.agent")));
	const at = item.talk?.row.newest.atMs;
	if (at !== undefined) top.append(element("span", "incoming__time", compactTime(at, now)));
	body.append(top);
	const text = workItemWords(item);
	if (text !== undefined) {
		const words = element("span", "incoming__words", text);
		withMessageLang(words, text);
		body.append(words);
	}
	open.append(lead, body, glyph(iconChevronRight, 16));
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
	/** The conversations changed: a message that came shows over the one open. */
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
	readonly open: () => LastConversation | undefined;
	/** Names the conversation on screen, of a computer or of an SSH host,
	 * while it shows alone: none over the list, or beside it. */
	readonly over: () => string | undefined;
	readonly openTalk: (talk: RecentListRow) => void;
}): IncomingBanner {
	let heard: Heard | undefined;
	let since = Date.now();
	/** The card, and the conversation it was shown over: it goes as that does. */
	let shown: { readonly item: WorkItem; readonly over: string } | undefined;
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
	const place = (entering = false) => {
		options.root.querySelector(".incoming")?.remove();
		const over = options.over();
		if (!shown || over === undefined || over !== shown.over) {
			if (shown) take();
			return;
		}
		const { item } = shown;
		const header = options.root.querySelector(".session > .session__header");
		header?.after(
			renderIncoming(item, Date.now(), { open: () => item.talk && options.openTalk(item.talk), dismiss: take }, entering),
		);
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
			const items = options.items();
			const next = nextIncoming(heard, items, options.open(), since);
			heard = next.heard;
			// Read elsewhere, or gone from the list: the card has nothing left to say.
			const key = shown?.item.talk?.key;
			if (key !== undefined && !items.some((item) => item.talk?.key === key && item.talk.row.unread > 0)) take();
			const over = options.over();
			if (!next.incoming || document.visibilityState === "hidden" || over === undefined) return;
			clearTimeout(leaving);
			const item = next.incoming;
			shown = { item, over };
			leaving = incomingWaits(item) ? undefined : setTimeout(take, PLAIN_CARD_MS);
			place(true);
			const text = workItemWords(next.incoming);
			said.textContent = [workItemName(next.incoming) ?? t("talk.agent"), text].filter(Boolean).join(": ");
		},
		place: () => place(),
		dispose: () => {
			document.removeEventListener("visibilitychange", visibility);
			take();
			said.remove();
		},
	};
}
