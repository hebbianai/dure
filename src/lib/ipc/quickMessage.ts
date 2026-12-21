// ipc/quickMessage — the quick message box (#3098): a small floating window
// the native side shows by the person's shortcut. It reaches no backend: the
// window that shows the app's alerts holds the draft and the Send
// (quickMessageHost.ts) and tells the box what to show; the box tells that
// window what the person did. Every payload is read at this boundary, and
// one that does not read is dropped.
import { invoke } from "@tauri-apps/api/core";
import { emit, emitTo } from "@tauri-apps/api/event";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import {
	QUICK_MESSAGE_INTENT_EVENT,
	QUICK_MESSAGE_SHOWN_EVENT,
	QUICK_MESSAGE_STATE_EVENT,
	QUICK_MESSAGE_WINDOW,
	type QuickMessageIntent,
	type QuickMessageState,
	readQuickMessageIntent,
	readQuickMessageState,
} from "@/lib/quickMessage/quickMessageProtocol";

/** Hides the box; its words stay with the main window. From the box or a
 * full window. */
export const quickMessageHide = () => invoke<void>("quick_message_hide");

/** Shows the box, as the person's shortcut does. From a full window. */
export const quickMessageShow = () => invoke<void>("quick_message_show");

/** Whether the native side holds the quick message shortcut: `off` when none
 * was asked for, `registered` while it holds the one asked for, `taken` when
 * another app holds it, `unsupported` when this desktop session lets no app
 * hold one. `invalid` is the native side's refusal of text that is no
 * shortcut it can hold, and `failed` any other failure. */
export type QuickMessageShortcutState = "off" | "registered" | "taken" | "unsupported" | "invalid" | "failed";

const SHORTCUT_ANSWERS: ReadonlySet<string> = new Set(["off", "registered", "taken", "unsupported"]);
/** How the native side's refusal of the text itself begins. */
const SHORTCUT_REFUSED_AS_TEXT = "quick_message_shortcut_invalid:";

/** Asks the native side to hold `accelerator` system-wide (null: hold none)
 * and reads its answer here. It never throws: a refusal and a failure are
 * answers too. From a full window; asking again for the shortcut already held
 * changes nothing, so any full window may ask. */
export async function quickMessageShortcutSet(accelerator: string | null): Promise<QuickMessageShortcutState> {
	let answer: unknown;
	try {
		answer = await invoke<unknown>("quick_message_shortcut_set", { accelerator });
	} catch (error) {
		console.warn("[quick-message] the shortcut was not held", error);
		const text = typeof error === "string" ? error : error instanceof Error ? error.message : "";
		return text.startsWith(SHORTCUT_REFUSED_AS_TEXT) ? "invalid" : "failed";
	}
	if (typeof answer === "string" && SHORTCUT_ANSWERS.has(answer)) return answer as QuickMessageShortcutState;
	console.warn("[quick-message] the shortcut's answer reads as none", answer);
	return "failed";
}

/** The box's height in logical pixels, as its content needs: the native side
 * keeps it within what it allows. From the box only. */
export const quickMessageResize = (height: number) => invoke<void>("quick_message_resize", { height });

/** The main window tells the box what to show. */
export const quickMessagePublish = (state: QuickMessageState) =>
	emitTo(QUICK_MESSAGE_WINDOW, QUICK_MESSAGE_STATE_EVENT, state);

/** The box tells the window that holds its draft what the person did. Only
 * that window listens. */
export const quickMessageTell = (intent: QuickMessageIntent) => emit(QUICK_MESSAGE_INTENT_EVENT, intent);

/** Calls `heard` with each thing the person did in the box, until the
 * returned promise's function is called. */
export function onQuickMessageIntent(heard: (intent: QuickMessageIntent) => void): Promise<() => void> {
	return listenWhenReady<unknown>(QUICK_MESSAGE_INTENT_EVENT, ({ payload }) => {
		const intent = readQuickMessageIntent(payload);
		if (intent) heard(intent);
	});
}

/** In the box: calls `heard` with each state the main window sends. */
export function onQuickMessageState(heard: (state: QuickMessageState) => void): Promise<() => void> {
	return listenWhenReady<unknown>(QUICK_MESSAGE_STATE_EVENT, ({ payload }) => {
		const state = readQuickMessageState(payload);
		if (state) heard(state);
	});
}

/** In the box: calls `shown` each time the native side shows it. */
export function onQuickMessageShown(shown: () => void): Promise<() => void> {
	return listenWhenReady<unknown>(QUICK_MESSAGE_SHOWN_EVENT, () => shown());
}
