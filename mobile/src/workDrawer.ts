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
		readonly openSession: (source: UnifiedSource) => void | Promise<void>;
	},
): ConversationBehind | undefined {
	if (!last) return undefined;
	if ("talk" in last) {
		const talk = recentList(said ?? []).find((each) => each.key === last.talk);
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

/** The conversation under the list, inert, and the edge of it that opens it.
 * `page` is the conversation's own screen; `name` is what it is called. */
export function drawerParts(
	page: HTMLElement,
	name: string,
	open: SwipeAction,
): { readonly behind: HTMLElement; readonly peek: HTMLElement } {
	const behind = element("div", "workspace__behind");
	behind.inert = true;
	behind.setAttribute("aria-hidden", "true");
	behind.append(page);
	const peek = element("button", "workspace__peek");
	peek.type = "button";
	peek.setAttribute("aria-label", t("work.peek", { name }));
	peek.append(element("span", "workspace__peek-grip"));
	peek.addEventListener("click", () => {
		if (!peek.closest(".workspace--sliding")) void open();
	});
	return { behind, peek };
}

// Match the two-column @media (min-width: 840px) in styles.css. The hidden
// sidebar has a box on phones too, and jsdom doesn't lay out the stylesheet.
const WIDE_WORKSPACE_PX = 840;

export function wideWorkspace(): boolean {
	return window.innerWidth >= WIDE_WORKSPACE_PX;
}

/** A redraw while a terminal detaches must keep the same endpoint. */
function holdDrawer(workspace: HTMLElement, closing: boolean): void {
	workspace.classList.add("workspace--sliding");
	workspace.style.setProperty("--work-offset", closing ? "-100%" : "100%");
}

/** Both screens translate the same detail layer. CSS adds the drawer's
 * starting position and limits travel to the width of the list. */
export function swipeDrawer<E extends HTMLElement>(
	surface: E,
	change: SwipeAction | undefined,
	{ closing = false, available, lock, restore }: {
		closing?: boolean;
		available?: () => boolean;
		lock?: () => void;
		restore?: () => void;
	} = {},
): E {
	let workspace: HTMLElement;
	let active = false;
	return swipeOpensList(surface, change, {
		closing,
		enabled() {
			return !wideWorkspace() && (active || !surface.closest(".workspace--sliding, .workspace--settling")) && (available?.() ?? true);
		},
		lock() {
			const host = surface.closest<HTMLElement>(".workspace");
			if (!host || host.classList.contains("workspace--sliding")) return false;
			workspace = host;
			active = true;
			workspace.classList.add("workspace--sliding");
			lock?.();
			return true;
		},
		move(dx) {
			workspace.style.setProperty("--work-offset", `${dx}px`);
		},
		settle(commit) {
			active = false;
			const detail = workspace.querySelector<HTMLElement>(".workspace__detail")!;
			// Flush the last move even if the lift arrived in the same frame.
			void getComputedStyle(detail).transform;
			workspace.classList.add("workspace--settling");
			workspace.style.setProperty("--work-offset", commit ? (closing ? "-100%" : "100%") : "0px");
			const done = async (complete: boolean) => {
				// The touch shield lasts only as long as the slide itself.
				workspace.classList.remove("workspace--settling");
				try {
					// A live terminal can keep this very screen mounted until detach resolves.
					if (complete && commit && workspace.isConnected && !wideWorkspace()) await commit();
				} finally {
					workspace.style.removeProperty("--work-offset");
					workspace.classList.remove("workspace--sliding");
					if (workspace.isConnected) restore?.();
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

/** A swipe or a press needs its original row. The listing itself stays current,
 * so a menu or navigation that redraws the list also consumes the update. */
export function createListingRedraw(sliding: () => boolean, redraw: (scope: "list" | "screen") => void) {
	let pressing = false;
	let deferred: "list" | "screen" | undefined;
	const busy = () => pressing || sliding();
	const restore = () => {
		if (!deferred || busy()) return;
		const scope = deferred;
		deferred = undefined;
		redraw(scope);
	};
	return {
		pressing(active: boolean) {
			pressing = active;
			// Let a tap's click or the hold's menu run before replacing the row.
			if (!active && deferred) setTimeout(restore, 0);
		},
		defer(scope: "list" | "screen") {
			if (!busy()) return false;
			// A background poll cannot replace a manual refresh or its notices.
			if (deferred !== "screen") deferred = scope;
			return true;
		},
		pending: () => deferred !== undefined,
		drawn() { deferred = undefined; },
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

/** Build the two columns once, whether side by side or stacked. */
function renderWorkspace(
	list: HTMLElement, home: boolean, under: ConversationBehind | undefined, page: HTMLElement | undefined,
): { workspace: HTMLElement; sidebar: HTMLElement; detail: HTMLDivElement } {
	const workspace = element("div", `workspace${home ? (under ? " workspace--drawer" : "") : " workspace--detail"}`);
	const sidebar = element("aside", "workspace__list");
	sidebar.setAttribute("aria-label", t("workspace.sessions"));
	sidebar.append(list);
	const detail = element("div", "workspace__detail");
	workspace.append(sidebar, detail);
	if (home) {
		const empty = element("section", "workspace__empty");
		empty.append(element("h1", undefined, t("workspace.selectSession")),
			element("p", undefined, t("workspace.selectSessionHint")));
		detail.append(empty);
	}
	if (under && page) {
		const parts = drawerParts(page, under.title, under.open);
		detail.append(parts.behind);
		workspace.append(parts.peek);
	}
	return { workspace, sidebar, detail };
}

/** Mount the workspace columns with drawer swipe and connecting-terminal cancellation wired. */
export function mountWorkspace(options: {
	readonly list: HTMLElement;
	readonly home: boolean;
	readonly under: ConversationBehind | undefined;
	readonly page: HTMLElement | undefined;
	readonly connecting: boolean;
	readonly holdOpen: boolean;
	readonly canClose: () => boolean;
	readonly close: SwipeAction;
	readonly cancel: () => void;
	readonly restore: () => void;
}): { workspace: HTMLElement; sidebar: HTMLElement; detail: HTMLDivElement } {
	const { list, home, under, page, connecting, holdOpen, canClose, close, cancel, restore } = options;
	if (connecting && page) {
		page.classList.add("session--connecting");
		const columns = renderWorkspace(list, false, undefined, undefined);
		columns.detail.append(swipeDrawer(page, cancel, { restore }));
		return columns;
	}
	const columns = renderWorkspace(list, home, under, page);
	if (holdOpen) holdDrawer(columns.workspace, false);
	if (under) swipeDrawer(columns.workspace, close, { closing: true, available: canClose, restore });
	return columns;
}
