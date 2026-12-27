// What each Dure window shows the person of the team space now (#1631): the
// conversation its Channels view shows, each conversation its Work screen
// shows side by side (#2651), and whether the newest message of each, and of
// the thread open beside it, is on screen. A window says so only while it
// has the person's focus and its page shows, and says nothing otherwise.
// Every window keeps what each window said, so whichever window sends the
// app's alerts knows whether the person is looking at a message.
import type { ChatMessagePlace } from "@/lib/team/chatAlerts";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import {
	currentWindowLabel,
	hearWindows,
	tellWindows,
} from "@/lib/platform/windowBroadcast";

/** A conversation as one window shows it. */
export interface ChatView {
	organization: string;
	conversation: string;
	/** The conversation's newest message is on screen. */
	latest: boolean;
	/** The thread open beside it, and whether its newest reply is on screen. */
	thread?: { root: number; latest: boolean };
}

/** Whether `view` shows the person the message at `place`: a top-level
 * message while its conversation's newest message is on screen, a reply
 * while its thread is open with its newest reply on screen. */
export function viewShows(view: ChatView, place: ChatMessagePlace): boolean {
	if (
		view.organization !== place.organization ||
		view.conversation !== place.conversation
	)
		return false;
	return place.thread === undefined
		? view.latest
		: view.thread?.root === place.thread && view.thread.latest;
}

/** What every window said it shows, by window label. */
export function createChatViews() {
	const views = new Map<string, readonly ChatView[]>();
	return {
		/** Every conversation `window` shows now; none forgets the window. */
		said(window: string, shown: readonly ChatView[]) {
			if (shown.length > 0) views.set(window, shown);
			else views.delete(window);
		},
		/** Whether some window shows the person the message at `place`. */
		shows(place: ChatMessagePlace): boolean {
			for (const shown of views.values())
				if (shown.some((view) => viewShows(view, place))) return true;
			return false;
		},
	};
}

export type ChatViews = ReturnType<typeof createChatViews>;

/** The views this window knows of, its own included. */
export const windowChatViews = createChatViews();

const CHAT_VIEW_EVENT = "team:chat-view";
const WINDOW_DESTROYED_EVENT = "tauri://destroyed";

const record = (value: unknown): Record<string, unknown> | undefined =>
	typeof value === "object" && value !== null && !Array.isArray(value)
		? (value as Record<string, unknown>)
		: undefined;

function readChatView(value: unknown): ChatView | undefined {
	const doc = record(value);
	if (
		!doc ||
		typeof doc.organization !== "string" ||
		typeof doc.conversation !== "string"
	)
		return undefined;
	if (typeof doc.latest !== "boolean") return undefined;
	const thread = record(doc.thread);
	const root = thread?.root;
	return {
		organization: doc.organization,
		conversation: doc.conversation,
		latest: doc.latest,
		...(thread &&
		typeof root === "number" &&
		Number.isSafeInteger(root) &&
		typeof thread.latest === "boolean"
			? { thread: { root, latest: thread.latest } }
			: {}),
	};
}

/** The views another window told of, when each reads as one: none while it
 * shows nothing of the team space. */
export function readChatViews(value: unknown): readonly ChatView[] | undefined {
	if (!Array.isArray(value)) return undefined;
	const views = value.flatMap((each) => readChatView(each) ?? []);
	return views.length === value.length ? views : undefined;
}

/** What each view of this window shows now, by who tells it. */
const told = new Map<object, ChatView>();

/** One for each view of this window that shows a conversation. It tells what
 * that view shows now, or that it shows nothing of the team space. What all
 * of them show is kept here and told to every other window. */
export function chatViewTeller(): (view: ChatView | null) => void {
	const teller = {};
	return (view) => {
		const window = currentWindowLabel();
		if (window === undefined) return;
		if (view) told.set(teller, view);
		else told.delete(teller);
		const shown = [...told.values()];
		windowChatViews.said(window, shown);
		tellWindows(CHAT_VIEW_EVENT, shown);
	};
}

/** Keeps what the other windows tell of their views in `views` until the
 * returned stop, which forgets them: unheard, they would go stale. A window
 * that is destroyed shows nothing, also when it went before it could say so. */
export function listenChatViews(
	views: ChatViews = windowChatViews,
): () => void {
	const destroyed = new Map<string, () => void>();
	const forgetWhenDestroyed = (window: string) => {
		if (destroyed.has(window)) return;
		destroyed.set(
			window,
			disposableListener(
				listenWhenReady<unknown>(
					WINDOW_DESTROYED_EVENT,
					() => views.said(window, []),
					{ target: { kind: "WebviewWindow", label: window } },
				),
			),
		);
	};
	const stopTold = hearWindows(
		CHAT_VIEW_EVENT,
		readChatViews,
		(window, shown) => {
			views.said(window, shown);
			if (shown.length > 0) forgetWhenDestroyed(window);
		},
	);
	return () => {
		stopTold();
		// This window's own views are kept by their tellers, heard or not.
		const own = currentWindowLabel();
		for (const [window, stop] of destroyed) {
			stop();
			if (window !== own) views.said(window, []);
		}
		destroyed.clear();
	};
}

let following: { stop: () => void; users: number } | undefined;

/** One listener keeps the other windows' views in `windowChatViews` while
 * anything here reads them: chat alerts, agents' notices (#2968). Each stop
 * lets go of its own share, once. */
export function followWindowChatViews(): () => void {
	following ??= { stop: listenChatViews(windowChatViews), users: 0 };
	following.users += 1;
	let held = true;
	return () => {
		if (!held || !following) return;
		held = false;
		following.users -= 1;
		if (following.users > 0) return;
		following.stop();
		following = undefined;
	};
}
