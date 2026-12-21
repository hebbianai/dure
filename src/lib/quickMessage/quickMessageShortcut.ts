// Holding the quick message shortcut (#3098). The person's choice is saved
// with the app's settings (`quickMessageShortcut`); the native side holds the
// key system-wide and is the one that knows what it holds. One window asks
// it: the window that shows the app's alerts (alertingWindowServices.ts), at
// start and after each change of the saved key, one ask at a time, so the
// asks reach it in order. Every full window reads what it holds once and
// follows what it announces after each ask; Settings and the menu bar row
// show only that, never an answer of their own call.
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
	/** The saved shortcut. */
	read?: () => string | null;
	/** Calls `changed` whenever the saved shortcut may have changed, until the
	 * returned function is called. */
	follow?: (changed: () => void) => () => void;
}

/** Has the native side hold the saved shortcut now and after each change of
 * it, until the returned function is called. One ask is under way at a time;
 * when it settles, it asks again only if the saved key is no longer the one
 * it asked for, so the last ask is always for the key saved last. Stopping
 * lets nothing go: as with the badge and the menu bar item, the window that
 * alerts next asks for the same key again, and the native side holds it. */
export function installQuickMessageShortcut({
	available = isTauri,
	read = () => useStore.getState().quickMessageShortcut,
	follow = (changed) =>
		useStore.subscribe((state, previous) => {
			if (state.quickMessageShortcut !== previous.quickMessageShortcut) changed();
		}),
	set = quickMessageShortcutSet,
}: FollowerDeps = {}): () => void {
	if (!available()) return () => undefined;
	/** What was last asked for; nothing yet at first. */
	let asked: string | null | undefined;
	let asking = false;
	let stopped = false;
	const sync = () => {
		if (stopped || asking) return;
		const accelerator = read();
		if (accelerator === asked) return;
		asked = accelerator;
		asking = true;
		set(accelerator)
			.catch((error) => console.warn("[quick-message] could not ask for the shortcut", error))
			.finally(() => {
				asking = false;
				sync();
			});
	};
	sync();
	const unfollow = follow(sync);
	return () => {
		stopped = true;
		unfollow();
	};
}
