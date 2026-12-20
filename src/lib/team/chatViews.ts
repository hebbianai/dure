// What each Dure window shows the person of the team space now (#1631): the
// conversation its Channels view shows, and whether the newest message of
// it, and of the thread open beside it, is on screen. A window says so only
// while it has the person's focus and its page shows, and says nothing
// otherwise. Every window keeps what each window said, so whichever window
// sends the app's alerts knows whether the person is looking at a message.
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
	const views = new Map<string, ChatView>();
	return {
		said(window: string, view: ChatView | null) {
			if (view) views.set(window, view);
			else views.delete(window);
		},
		/** Whether some window shows the person the message at `place`. */
		shows(place: ChatMessagePlace): boolean {
			for (const view of views.values())
				if (viewShows(view, place)) return true;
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

/** A view another window told of, when it reads as one. */
export function readChatView(value: unknown): ChatView | null | undefined {
	if (value === null) return null;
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

/** This window shows `view` now, or nothing of the team space: kept here and
 * told to every other window. */
export function sayChatView(view: ChatView | null): void {
	const window = currentWindowLabel();
	if (window === undefined) return;
	windowChatViews.said(window, view);
	tellWindows(CHAT_VIEW_EVENT, view);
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
					() => views.said(window, null),
					{ target: { kind: "WebviewWindow", label: window } },
				),
			),
		);
	};
	const stopTold = hearWindows(
		CHAT_VIEW_EVENT,
		readChatView,
		(window, view) => {
			views.said(window, view);
			if (view) forgetWhenDestroyed(window);
		},
	);
	return () => {
		stopTold();
		// This window's own view is kept by sayChatView, heard or not.
		const own = currentWindowLabel();
		for (const [window, stop] of destroyed) {
			stop();
			if (window !== own) views.said(window, null);
		}
		destroyed.clear();
	};
}

let following: { stop: () => void; users: number } | undefined;

/** Keeps what the other windows tell of their views in `windowChatViews`
 * while anything in this window reads it: the team's chat alerts and the
 * agents' notices (#2968) share one listener. Each stop lets go of its own
 * share, once. */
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
