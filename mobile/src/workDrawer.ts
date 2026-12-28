/**
 * The Work list as a drawer over the conversation it was opened from (#3089):
 * below 840px the conversation stays drawn under the list, slid aside, and
 * its dimmed edge closes the list onto it (`workList.css`). Wider, the list
 * is the sidebar and the conversation's place shows the empty detail.
 */

import { type RecentListRow, type RecentSource, recentList } from "@/lib/team/recentConversations";
import { hubSessionOrigin, sourceOpenable, type UnifiedRow, type UnifiedSource } from "./allSessions";
import { opensChatOnly } from "./chat";
import { element } from "./dom";
import { HOLD_SLOP } from "./holdDrag";
import { t } from "./i18n";
import { holdsConversation, type LastConversation } from "./lastConversation";
import { type RemoteSession, sessionTitle } from "./sessions";
import { type SwipeAction, swipeOpensList } from "./swipeToList";
import { type WorkList, workItems } from "./workList";

/** The chat drawn under the list, as its screen names it, where one opens
 * without attaching: a conversation, or a chat-owned agent's chat. */
type BehindChat =
	| { readonly kind: "talk"; readonly talk: RecentListRow }
	| {
			readonly kind: "agent-chat";
			readonly source: ReturnType<typeof hubSessionOrigin>;
			readonly session: RemoteSession;
	  };

/** The conversation home stands over. */
export interface ConversationBehind {
	readonly title: string;
	readonly machine: string;
	/** Its chat; none for a terminal, whose header stands over an empty page. */
	readonly chat?: BehindChat;
	/** A terminal may already have a chat mounted when the drawer opens. */
	readonly terminal?: { readonly source: ReturnType<typeof hubSessionOrigin>; readonly session: RemoteSession };
	/** Closes the list onto it. */
	readonly open: SwipeAction;
}

/**
 * The conversation the person last had open (`last`), as home stands over
 * it, found among what the computers list: a conversation in `said`, or an
 * agent's session in `rows` that opens. None once its computer no longer
 * lists it or its agent never started, so the app opens on the list alone.
 */
export function conversationBehind(
	last: LastConversation | undefined,
	said: readonly RecentSource[] | undefined,
	rows: readonly UnifiedRow[],
	ways: {
		readonly openTalk: (talk: RecentListRow) => void | Promise<void>;
		readonly selected?: RecentListRow & { match: number };
		readonly openSession: (source: UnifiedSource) => void | Promise<void>;
	},
): ConversationBehind | undefined {
	if (!last) return undefined;
	if ("talk" in last) {
		// A selected search result can be older than the list. Keep the same
		// message open under Work, including when the drawer slides shut.
		const talk = ways.selected?.key === last.talk
			? ways.selected
			: recentList(said ?? []).find((each) => each.key === last.talk);
		// A start that failed opens its own sheet from the list, never a conversation.
		if (!talk || talk.row.failedStart) return undefined;
		const party = talk.row.with.find((each) => each.kind === "agent");
		return {
			title: party?.name ?? t("talk.agent"),
			machine: talk.source.label,
			chat: { kind: "talk", talk },
			open: () => ways.openTalk(talk),
		};
	}
	const row = rows.find(
		({ source, sessionId }) => source.kind === "hub" && source.hubId === last.hubId && sessionId === last.sessionId,
	);
	if (row?.source.kind !== "hub" || (!sourceOpenable(row.source) && !opensChatOnly(row.source.session)))
		return undefined;
	const { source } = row;
	const origin = hubSessionOrigin(source);
	const chat: BehindChat | undefined = opensChatOnly(source.session)
		? {
				kind: "agent-chat",
				source: origin,
				session: source.session,
			}
		: undefined;
	return {
		title: sessionTitle(source.session),
		machine: origin.label,
		...(chat ? { chat } : { terminal: { source: origin, session: source.session } }),
		open: () => ways.openSession(source),
	};
}

/** What tells one conversation behind home from another, as drawn: home is
 * drawn whole when it changes (`app.ts`). */
export function behindKey(last: LastConversation | undefined, behind: ConversationBehind | undefined): string | undefined {
	return behind && JSON.stringify([last, behind.title, behind.machine]);
}

/** What the list button counts: the rows the list shows that wait for the
 * person (Search alone reaches `others`), but the conversation open now, which
 * the person is already in. */
export function waitingElsewhere(list: WorkList, open: LastConversation | undefined): number {
	return workItems(list).filter((item) => item.waits && !list.others.includes(item) && !holdsConversation(item, open)).length;
}

// Match the two-column @media (min-width: 840px) in styles.css. The hidden
// sidebar has a box on phones too, and jsdom doesn't lay out the stylesheet.
const WIDE_WORKSPACE_PX = 840;

export function wideWorkspace(): boolean {
	return window.innerWidth >= WIDE_WORKSPACE_PX;
}

/** A swipe or a press needs its original row. The listing itself stays current,
 * so a menu or navigation that redraws the list also consumes the update. */
export function createListingRedraw(sliding: () => boolean, redraw: (scope: "list" | "screen") => void) {
	let pressing = false;
	let deferred: "list" | "screen" | undefined;
	let results: (() => void) | undefined;
	const busy = () => pressing || sliding();
	const restore = () => {
		if (busy()) return;
		const scope = deferred;
		deferred = undefined;
		if (scope) redraw(scope);
		const draw = results;
		results = undefined;
		draw?.();
	};
	return {
		pressing(active: boolean) {
			pressing = active;
			// Let a tap's click or the hold's menu run before replacing the row.
			if (!active && (deferred || results)) setTimeout(restore, 0);
		},
		// Search redraws just the results so typing keeps its keyboard.
		results(draw: () => void) {
			if (busy()) results = draw;
			else {
				results = undefined;
				draw();
			}
		},
		defer(scope: "list" | "screen") {
			if (!busy()) return false;
			// A background poll cannot replace a manual refresh or its notices.
			if (deferred !== "screen") deferred = scope;
			return true;
		},
		pending: () => deferred !== undefined || results !== undefined,
		drawn() { deferred = undefined; results = undefined; },
		restore,
	};
}

/** Token-fenced drawer slide tracker so stale async navigations cannot clear a newer swipe. */
export function createDrawerSlide<S>() {
	let current: { readonly screen: S; readonly id: number } | undefined;
	let nextId = 0;
	return {
		active: () => current !== undefined,
		from: (screen: S) => current?.screen === screen,
		clear: () => { current = undefined; },
		consume: (screen: S) => { if (current?.screen !== screen) current = undefined; },
		wrap: (screen: () => S, navigate: SwipeAction, redraw: () => void): SwipeAction => async () => {
			const id = ++nextId, from = screen();
			current = { screen: from, id };
			try { await navigate(); } finally {
				// A superseded navigation can finish without changing screens.
				if (current?.id === id) { current = undefined; redraw(); }
			}
		},
	};
}

/** Mount a session chat and keep its composer inert while reconnecting. */
export function mountComposer(
	container: HTMLElement,
	controller: { readonly mount: (container: HTMLElement) => void } | undefined,
	off = false,
): void {
	controller?.mount(container);
	const composer = container.querySelector<HTMLElement>(".chat__composer");
	if (composer) composer.inert = off;
}

/** What a swipe on the screen that stands leads to; none where it leads nowhere. */
interface Swipes {
	/** Right, from a conversation: opens the list. */
	readonly open?: SwipeAction;
	/** Left, on the list: closes it onto the conversation under it. */
	readonly close?: SwipeAction;
	readonly available?: () => boolean;
	/** The drag begins, before its first frame. */
	readonly lock?: () => void;
	/** It was taken back, or led nowhere: the same screen stands. */
	readonly restore?: () => void;
}

/**
 * The list and the open conversation, side by side or one over the other. The
 * one node stands through every render, so a slide ends in the very nodes it
 * moved. Both ways it is one number, `--work-progress`: 0 is the
 * conversation, 1 the list, and `workList.css` draws the page's place, its dim
 * and the grip from it.
 */
export function createWorkspace() {
	const node = element("div", "workspace");
	const sidebar = element("aside", "workspace__list");
	const detail = element("div", "workspace__detail");
	node.append(sidebar, detail);
	const peek = element("button", "workspace__peek");
	peek.type = "button";
	peek.append(element("span", "workspace__peek-grip"));
	let under: ConversationBehind | undefined;
	let swipes: Swipes = {};
	/** Names the slide that is on. What stands anew ends it, so its late
	 * navigation can't touch a newer one. */
	let turn = 0;
	/** The slide a finger holds. */
	let dragging: number | undefined;
	const sliding = () => node.classList.contains("workspace--sliding");
	const follow = (progress: number) => node.style.setProperty("--work-progress", String(progress));

	function rest(): void {
		node.classList.remove("workspace--sliding", "workspace--settling");
		node.style.removeProperty("--work-progress");
		if (!under) peek.remove();
	}

	peek.addEventListener("click", () => {
		if (!sliding()) void under?.open();
	});

	for (const closing of [false, true]) {
		const way = () => (closing ? swipes.close : swipes.open);
		swipeOpensList(node, () => way()?.(), {
			closing,
			enabled: () =>
				!wideWorkspace() && (dragging === undefined ? !sliding() : dragging === turn) && way() !== undefined && (swipes.available?.() ?? true),
			lock() {
				if (sliding()) return false;
				dragging = ++turn;
				node.classList.add("workspace--sliding");
				follow(closing ? 1 : 0);
				node.append(peek);
				swipes.lock?.();
				return true;
			},
			move(dx) {
				// The list is as wide as the page travels. The slop the finger spent
				// before the drag began is not travel, or the page would jump by it.
				const travelled = (Math.abs(dx) - HOLD_SLOP) * Math.sign(dx) / (sidebar.offsetWidth || window.innerWidth);
				follow(Math.min(1, Math.max(0, (closing ? 1 : 0) + travelled)));
			},
			settle(commit) {
				const mine = dragging;
				dragging = undefined;
				if (mine !== turn) return;
				// Flush the last move even if the lift arrived in the same frame.
				void getComputedStyle(detail).transform;
				node.classList.add("workspace--settling");
				follow(Boolean(commit) !== closing ? 1 : 0);
				const done = async (complete: boolean) => {
					if (mine !== turn) return;
					// The touch shield lasts only as long as the slide itself.
					node.classList.remove("workspace--settling");
					try {
						// A live terminal can keep this very screen mounted until detach resolves.
						if (complete && commit && node.isConnected && !wideWorkspace()) await commit();
					} finally {
						if (mine === turn) {
							rest();
							swipes.restore?.();
						}
					}
				};
				// No transition when already at the endpoint or motion is reduced.
				const slide = detail.getAnimations?.().find((animation) =>
					"transitionProperty" in animation && animation.transitionProperty === "transform");
				if (slide) void slide.finished.then(() => done(true), () => done(false));
				else void done(true);
			},
		});
	}

	/** Puts `screens` into the detail; one that stands there already is not moved. */
	function put(...screens: HTMLElement[]): void {
		for (const child of [...detail.children]) if (!screens.includes(child as HTMLElement)) child.remove();
		for (const screen of screens) if (screen.parentElement !== detail) detail.append(screen);
	}

	/** A conversation under the list is drawn but inert. */
	function cover(page: HTMLElement, covered: boolean): void {
		const focused = document.activeElement;
		// The keyboard goes down with the page it types into.
		if (covered && focused instanceof HTMLElement && page.contains(focused)) focused.blur();
		page.classList.toggle("workspace__behind", covered);
		page.inert = covered;
		if (covered) page.setAttribute("aria-hidden", "true");
		else page.removeAttribute("aria-hidden");
	}

	return {
		node,
		sidebar,
		sliding,
		/** The list stands, over `page` where a conversation is `behind` it. */
		showList(behind?: ConversationBehind, page?: HTMLElement): void {
			turn += 1;
			under = behind;
			sidebar.setAttribute("aria-label", t("workspace.sessions"));
			node.className = `workspace${behind ? " workspace--drawer" : ""}`;
			rest();
			const empty = element("section", "workspace__empty");
			empty.append(element("h1", undefined, t("workspace.selectSession")),
				element("p", undefined, t("workspace.selectSessionHint")));
			if (page) cover(page, true);
			put(...(page ? [page, empty] : [empty]));
			if (!behind) return;
			peek.setAttribute("aria-label", t("work.peek", { name: behind.title }));
			if (peek.parentElement !== node) node.append(peek);
		},
		/** `screens` stand, the first the conversation's own. `held`: the slide that
		 * leaves them has ended, and the list stays in sight until they are left. */
		showScreen(screens: readonly HTMLElement[], held = false): void {
			under = undefined;
			sidebar.setAttribute("aria-label", t("workspace.sessions"));
			if (!held) {
				turn += 1;
				node.className = "workspace workspace--detail";
				rest();
			}
			for (const screen of screens) cover(screen, false);
			put(...screens);
		},
		/** What a swipe does from here on. */
		swipe(next: Swipes): void {
			swipes = next;
		},
	};
}
