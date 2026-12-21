// Holding the quick message shortcut (#3098). The person's choice is saved
// with the app's settings (`quickMessageShortcut`); the native side holds the
// key system-wide. The window that shows the app's alerts asks it to hold the
// saved key at start and whenever the setting changes
// (alertingWindowServices.ts), and Settings asks too when the person records
// or clears one, so its row shows the answer in any full window. Each window
// keeps the last answer it got, in memory only: the menu bar row shows the
// key beside it while it is held.
import { create } from "zustand";
import { isTauri } from "@/lib/ipc/core";
import { type QuickMessageShortcutState, quickMessageShortcutSet } from "@/lib/ipc/quickMessage";
import { useStore } from "@/store";

/** The native side's last answer in this window, and what it was asked to
 * hold. */
interface QuickMessageShortcutAnswer {
	accelerator: string | null;
	state: QuickMessageShortcutState;
}

export const useQuickMessageShortcutAnswer = create<{ last: QuickMessageShortcutAnswer | null }>(() => ({
	last: null,
}));

/** The shortcut the native side holds now, as this window last heard. */
export function heldQuickMessageShortcut(): string | null {
	const { last } = useQuickMessageShortcutAnswer.getState();
	return last?.state === "registered" ? last.accelerator : null;
}

interface ApplyDeps {
	/** Whether a native side is there to hold it. */
	available?: () => boolean;
	set?: (accelerator: string | null) => Promise<QuickMessageShortcutState>;
}

/** Counts the asks in this window, so only the latest one's answer is kept. */
let asked = 0;

/** Asks the native side to hold `accelerator` (null: none) and keeps its
 * answer. Where no native side is there, nothing is asked and nothing kept. */
export async function applyQuickMessageShortcut(
	accelerator: string | null,
	{ available = isTauri, set = quickMessageShortcutSet }: ApplyDeps = {},
): Promise<QuickMessageShortcutState | undefined> {
	if (!available()) return undefined;
	const mine = ++asked;
	const state = await set(accelerator);
	// An answer to an older ask would show a key the person has since changed.
	if (mine === asked) useQuickMessageShortcutAnswer.setState({ last: { accelerator, state } });
	return state;
}

interface FollowerDeps {
	available?: () => boolean;
	/** The saved shortcut. */
	read?: () => string | null;
	/** Calls `changed` whenever the saved shortcut may have changed, until the
	 * returned function is called. */
	follow?: (changed: () => void) => () => void;
	apply?: (accelerator: string | null) => Promise<unknown>;
}

/** Has the native side hold the saved shortcut now and after each change of
 * it, until the returned function is called. Stopping lets nothing go: as
 * with the badge and the menu bar item, the window that alerts next asks
 * for the same key again, and the answer is that it is held. */
export function installQuickMessageShortcut({
	available = isTauri,
	read = () => useStore.getState().quickMessageShortcut,
	follow = (changed) =>
		useStore.subscribe((state, previous) => {
			if (state.quickMessageShortcut !== previous.quickMessageShortcut) changed();
		}),
	apply = applyQuickMessageShortcut,
}: FollowerDeps = {}): () => void {
	if (!available()) return () => undefined;
	/** What was last asked for; nothing yet at first. */
	let applied: string | null | undefined;
	const sync = () => {
		const accelerator = read();
		if (accelerator === applied) return;
		applied = accelerator;
		apply(accelerator).catch((error) => {
			console.warn("[quick-message] could not ask for the shortcut", error);
		});
	};
	sync();
	return follow(sync);
}
