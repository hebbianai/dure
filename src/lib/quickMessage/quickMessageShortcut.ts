// Holding the quick message shortcut (#3098). The person's choice is saved
// with the app's settings (`quickMessageShortcut`); the native side holds the
// key system-wide and is the one that knows what it holds. Every full window
// reads what it holds once and follows what it announces after each ask;
// Settings and the menu bar row show only that, never an answer of their own
// call. One window keeps the two equal: the window that shows the app's
// alerts (alertingWindowServices.ts) asks for the saved key whenever the
// native side holds another, one ask at a time.
import { create } from "zustand";
import { isTauri } from "@/lib/ipc/core";
import {
	onQuickMessageShortcutState,
	type QuickMessageShortcutAnswer,
	type QuickMessageShortcutState,
	quickMessageShortcutSet,
	quickMessageShortcutState,
} from "@/lib/ipc/quickMessage";
import { useStore } from "@/store";

/** What the native side last said it holds, as this window heard it (null
 * until it says), and whether this window follows it yet. */
export const useQuickMessageShortcutState = create<{ native: QuickMessageShortcutState | null; followed: boolean }>(
	() => ({ native: null, followed: false }),
);

interface FollowStateDeps {
	/** Whether a native side is there to say. */
	available?: () => boolean;
	read?: () => Promise<QuickMessageShortcutState | null>;
	listen?: (heard: (state: QuickMessageShortcutState) => void) => Promise<() => void>;
}

/** Starts following what the native side holds, once per window: each state
 * it announces, then what it holds now. A state announced before that read
 * answers is newer, so the read is then dropped. It follows for the window's
 * life. */
export function followQuickMessageShortcutState({
	available = isTauri,
	read = quickMessageShortcutState,
	listen = onQuickMessageShortcutState,
}: FollowStateDeps = {}): void {
	if (useQuickMessageShortcutState.getState().followed || !available()) return;
	useQuickMessageShortcutState.setState({ followed: true });
	let heard = false;
	void (async () => {
		try {
			await listen((native) => {
				heard = true;
				useQuickMessageShortcutState.setState({ native });
			});
		} catch (error) {
			console.warn("[quick-message] could not follow the shortcut's state", error);
		}
		const native = await read();
		if (native && !heard) useQuickMessageShortcutState.setState({ native });
	})();
}

/** What the native side said about the saved key, or null while it has said
 * nothing about that key (a key just saved, not asked for yet) or none is
 * saved. */
export function savedShortcutAnswer(
	saved: string | null,
	native: QuickMessageShortcutState | null,
): QuickMessageShortcutAnswer | null {
	return saved !== null && native?.accelerator === saved ? native.answer : null;
}

/** The saved shortcut while the native side says it holds that key. */
export function heldQuickMessageShortcut(): string | null {
	const saved = useStore.getState().quickMessageShortcut;
	const { native } = useQuickMessageShortcutState.getState();
	return savedShortcutAnswer(saved, native) === "registered" ? saved : null;
}

/** Calls `changed` whenever what heldQuickMessageShortcut reads may have
 * changed, until the returned function is called. Starts following the
 * native side in this window. */
export function followHeldQuickMessageShortcut(changed: () => void): () => void {
	followQuickMessageShortcutState();
	const stops = [
		useQuickMessageShortcutState.subscribe(changed),
		useStore.subscribe((state, previous) => {
			if (state.quickMessageShortcut !== previous.quickMessageShortcut) changed();
		}),
	];
	return () => {
		for (const stop of stops) stop();
	};
}

interface AskDeps {
	available?: () => boolean;
	set?: (accelerator: string | null) => Promise<void>;
}

/** What Settings does with the key the person recorded (null: cleared): it
 * saves it, and the alerting window's follower asks for it. Recording the
 * saved key again while it isn't held is a retry: the setting stays the same,
 * so nothing else would ask, and it is asked for here. */
export function chooseQuickMessageShortcut(
	next: string | null,
	{ available = isTauri, set = quickMessageShortcutSet }: AskDeps = {},
): void {
	const { quickMessageShortcut: saved, setQuickMessageShortcut } = useStore.getState();
	if (next !== saved) setQuickMessageShortcut(next);
	else if (next !== null && available() && heldQuickMessageShortcut() !== next) void set(next);
}

interface FollowerDeps extends AskDeps {
	/** Starts following what the native side holds in this window. */
	followNative?: () => void;
	/** Calls `back` each time the person comes back to this window, until the
	 * returned function is called. */
	whenBack?: (back: () => void) => () => void;
}

function whenWindowTakesFocus(back: () => void): () => void {
	window.addEventListener("focus", back);
	return () => window.removeEventListener("focus", back);
}

/** Keeps what the native side holds equal to the saved shortcut until the
 * returned function is called: whenever the two differ and no ask of its own
 * is under way, it asks for the saved key. One rule covers start, a change of
 * the saved key, and asks that settle in any order (a Settings retry that
 * lands after a clear shows up as a state that differs, and is asked away).
 * The native side answers with the text it was given, so after one ask the
 * two are equal and it asks no more; at a reload it already holds the saved
 * key, and nothing is asked. A key another program held is the exception:
 * that program may let go, and nothing says so, so the key is asked for
 * again each time the person comes back to this window. Stopping lets
 * nothing go: as with the badge and the menu bar item, the window that
 * alerts next keeps the same key. */
export function installQuickMessageShortcut({
	available = isTauri,
	set = quickMessageShortcutSet,
	followNative = followQuickMessageShortcutState,
	whenBack = whenWindowTakesFocus,
}: FollowerDeps = {}): () => void {
	if (!available()) return () => undefined;
	let asking = false;
	let stopped = false;
	/** How many times the native side has said what it holds. An ask that
	 * settles before its word arrives waits for that word to compare. */
	let heard = 0;
	const ask = (saved: string | null) => {
		asking = true;
		const heardBefore = heard;
		set(saved)
			.catch((error) => console.warn("[quick-message] could not ask for the shortcut", error))
			.finally(() => {
				asking = false;
				if (heard !== heardBefore) sync();
			});
	};
	const sync = () => {
		const { native } = useQuickMessageShortcutState.getState();
		const saved = useStore.getState().quickMessageShortcut;
		// Until the native side says what it holds, there is nothing to compare.
		if (stopped || asking || !native || native.accelerator === saved) return;
		ask(saved);
	};
	const askAgainIfTaken = () => {
		const { native } = useQuickMessageShortcutState.getState();
		const saved = useStore.getState().quickMessageShortcut;
		if (stopped || asking || savedShortcutAnswer(saved, native) !== "taken") return;
		ask(saved);
	};
	const stops = [
		useQuickMessageShortcutState.subscribe((state, previous) => {
			if (state.native === previous.native) return;
			heard += 1;
			sync();
		}),
		useStore.subscribe((state, previous) => {
			if (state.quickMessageShortcut !== previous.quickMessageShortcut) sync();
		}),
		whenBack(askAgainIfTaken),
	];
	followNative();
	sync();
	return () => {
		stopped = true;
		for (const stop of stops) stop();
	};
}
