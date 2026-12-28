// ipc/quickMessage — the quick message box (#3098): a small floating window
// the native side shows by the person's shortcut. It reaches no backend: the
// window that shows the app's alerts holds the draft and the Send
// (quickMessageHost.ts) and tells the box what to show; the box tells that
// window what the person did. Every payload is read at this boundary, and
// one that does not read is dropped.
import { invoke } from "@tauri-apps/api/core";
import { emit, emitTo } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import {
	type QuickPicture,
	type QuickPictureOf,
	type QuickPicturePort,
	type QuickPictureRefusal,
	quickPictureRefusal,
	readQuickPicture,
	readQuickPictureOf,
} from "@/lib/quickMessage/quickMessagePicture";
import {
	QUICK_MESSAGE_HIDDEN_EVENT,
	QUICK_MESSAGE_IN_BOX_EVENT,
	QUICK_MESSAGE_INTENT_EVENT,
	QUICK_MESSAGE_SHOWN_EVENT,
	QUICK_MESSAGE_STATE_EVENT,
	QUICK_MESSAGE_WINDOW,
	type QuickMessageIntent,
	type QuickMessageState,
	readQuickMessageInBox,
	readQuickMessageIntent,
	readQuickMessageState,
} from "@/lib/quickMessage/quickMessageProtocol";

/** Hides the box; its words stay with the main window. `handedOver`: this
 * app's own window came forward for the person and keeps the front, which
 * otherwise goes back to the other app that had it last. From the box or a
 * full window. */
export const quickMessageHide = (handedOver = false) => invoke<void>("quick_message_hide", { handedOver });

/** Shows the box, as the person's shortcut does. From a full window. */
export const quickMessageShow = () => invoke<void>("quick_message_show");

/** What the native side says of the quick message shortcut: `off` when it
 * was asked to hold none, `registered` while it holds the key, `taken` when
 * another app holds it, `unsupported` when this desktop session lets no app
 * hold one, and `invalid` when it refused the text as no shortcut it can
 * hold. */
export type QuickMessageShortcutAnswer = "off" | "registered" | "taken" | "unsupported" | "invalid";

/** The shortcut text the native side was last asked to hold, and its answer.
 * Before any ask: none, `off`. */
export interface QuickMessageShortcutState {
	accelerator: string | null;
	answer: QuickMessageShortcutAnswer;
}

/** The native side to every window, after each ask settles. */
const QUICK_MESSAGE_SHORTCUT_EVENT = "quick-message:shortcut";
const SHORTCUT_ANSWERS: ReadonlySet<string> = new Set(["off", "registered", "taken", "unsupported", "invalid"]);

function readShortcutState(payload: unknown): QuickMessageShortcutState | null {
	if (typeof payload !== "object" || payload === null) return null;
	const { accelerator, answer } = payload as Record<string, unknown>;
	if (!(accelerator === null || typeof accelerator === "string")) return null;
	if (typeof answer !== "string" || !SHORTCUT_ANSWERS.has(answer)) return null;
	return { accelerator, answer: answer as QuickMessageShortcutAnswer };
}

/** Asks the native side to hold `accelerator` system-wide (null: hold none).
 * It settles once the native side has answered, and never throws: what it
 * holds comes to every window as its state (onQuickMessageShortcutState).
 * From a full window. */
export async function quickMessageShortcutSet(accelerator: string | null): Promise<void> {
	try {
		await invoke<unknown>("quick_message_shortcut_set", { accelerator });
	} catch (error) {
		console.warn("[quick-message] the shortcut was not held", error);
	}
}

/** What the native side holds now, or null when it says nothing that reads.
 * From a full window. */
export async function quickMessageShortcutState(): Promise<QuickMessageShortcutState | null> {
	try {
		const state = readShortcutState(await invoke<unknown>("quick_message_shortcut_state"));
		if (!state) console.warn("[quick-message] the shortcut's state reads as none");
		return state;
	} catch (error) {
		console.warn("[quick-message] could not read the shortcut's state", error);
		return null;
	}
}

/** Calls `heard` with each state the native side announces, until the
 * returned promise's function is called. */
export function onQuickMessageShortcutState(heard: (state: QuickMessageShortcutState) => void): Promise<() => void> {
	return listenWhenReady<unknown>(QUICK_MESSAGE_SHORTCUT_EVENT, ({ payload }) => {
		const state = readShortcutState(payload);
		if (state) heard(state);
	});
}

/** The box's height in logical pixels, as its content needs: the native side
 * keeps it within what it allows. From the box only. */
export const quickMessageResize = (height: number) => invoke<void>("quick_message_resize", { height });

/** What a press of the box's picture button would take now, or null where
 * this system takes no picture: the box then shows no button. It asks the
 * system for nothing, and never throws. From the box only. */
async function quickMessageCaptureTarget(): Promise<QuickPictureOf | null> {
	try {
		return readQuickPictureOf(await invoke<unknown>("quick_message_capture_target"));
	} catch (error) {
		console.warn("[quick-message] could not learn what a picture would be of", error);
		return null;
	}
}

/** Takes the picture, having the system ask the person nothing: where it
 * has not asked them yet, or has not allowed it, none is taken and the
 * answer says which. It never throws. From the box only. */
async function quickMessageCapture(): Promise<QuickPicture | QuickPictureRefusal> {
	try {
		const picture = readQuickPicture(await invoke<unknown>("quick_message_capture"));
		if (!picture) console.warn("[quick-message] the picture reads as none");
		return picture ?? "failed";
	} catch (error) {
		const refusal = quickPictureRefusal(error);
		if (refusal === "failed") console.warn("[quick-message] the picture was not taken", error);
		return refusal;
	}
}

/** Has the system ask the person to let the app see other apps' windows,
 * which it does at most once. Whether the app might already. It never
 * throws. From the box only, when the person pressed for it. */
async function quickMessageCaptureAsk(): Promise<boolean> {
	try {
		return (await invoke<unknown>("quick_message_capture_ask")) === true;
	} catch (error) {
		console.warn("[quick-message] the system was not asked", error);
		return false;
	}
}

/** The system's part of the box's picture. The permission the system asks
 * for it is the one its settings list as screen recording. */
export const quickMessagePicture: QuickPicturePort = {
	target: quickMessageCaptureTarget,
	take: quickMessageCapture,
	ask: quickMessageCaptureAsk,
	// The box's own command: the app's general one answers full windows only.
	openSettings: () => {
		invoke("quick_message_capture_settings").catch((error) =>
			console.warn("[quick-message] could not open the system's settings", error),
		);
	},
};

/** The box takes the focus for its own window again. From the box only. */
export const quickMessageTakeFocus = () => getCurrentWindow().setFocus();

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

/** In the box, on macOS: calls `hidden` each time the native side hid it. */
export function onQuickMessageHidden(hidden: () => void): Promise<() => void> {
	return listenWhenReady<unknown>(QUICK_MESSAGE_HIDDEN_EVENT, () => hidden());
}

/** Authoritative native focus state of the box: `true` when the person is in
 * it, `false` when they left it, `null` while it is not on screen, and
 * `undefined` if the native side could not be reached. From the box only. */
export async function quickMessageInBox(): Promise<boolean | null | undefined> {
	try {
		const inBox = await invoke<unknown>("quick_message_in_box");
		return typeof inBox === "boolean" || inBox === null ? inBox : undefined;
	} catch (error) {
		console.warn("[quick-message] could not learn whether the person is in the box", error);
		return undefined;
	}
}

/** Whether the box is on screen, as the native side has it. One that does
 * not say counts as on screen. From the box only. */
export async function quickMessageOnScreen(): Promise<boolean> {
	return (await quickMessageInBox()) !== null;
}

/** In the box, on macOS: calls `heard` each time the native side says the
 * person came into the box or left it, and once with where they are now if
 * the box is on screen: one shown as it is built is told before its page
 * listens. `false` always means that they were in it. */
export async function onQuickMessageInBox(heard: (inBox: boolean) => void): Promise<() => void> {
	let told = false;
	const stop = await listenWhenReady<unknown>(QUICK_MESSAGE_IN_BOX_EVENT, ({ payload }) => {
		const inBox = readQuickMessageInBox(payload);
		if (inBox === undefined) return;
		told = true;
		heard(inBox);
	});
	invoke<boolean | null>("quick_message_in_box")
		.then((inBox) => {
			// What was said since it asked is newer.
			if (!told && typeof inBox === "boolean") heard(inBox);
		})
		.catch((error) => console.warn("[quick-message] could not ask whether the person is in the box", error));
	return () => {
		told = true;
		stop();
	};
}
