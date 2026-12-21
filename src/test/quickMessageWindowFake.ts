// The quick message box's window (#3098) over a made-up main window and
// native side: test files mock @/lib/ipc/quickMessage with
// `fakeQuickMessageIpc`, then read what the box said in `quickWindow.told`
// and answer it with `answerQuickWindow`.
import { act } from "@testing-library/react";
import { vi } from "vitest";
import type { QuickMessageAsk, QuickMessageIntent, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";

export const quickWindow = {
	/** What the box told the main window, in order. */
	told: [] as QuickMessageIntent[],
	heard: undefined as ((state: QuickMessageState) => void) | undefined,
	shown: undefined as (() => void) | undefined,
	hide: vi.fn(async () => {}),
	resize: vi.fn(async (_height: number) => {}),
	reset() {
		quickWindow.told.length = 0;
		quickWindow.heard = undefined;
		quickWindow.shown = undefined;
		quickWindow.hide.mockClear();
		quickWindow.resize.mockClear();
	},
};

export const fakeQuickMessageIpc = {
	quickMessageTell: async (intent: QuickMessageIntent) => {
		quickWindow.told.push(intent);
	},
	onQuickMessageState: async (heard: (state: QuickMessageState) => void) => {
		quickWindow.heard = heard;
		return () => {
			if (quickWindow.heard === heard) quickWindow.heard = undefined;
		};
	},
	onQuickMessageShown: async (shown: () => void) => {
		quickWindow.shown = shown;
		return () => {
			if (quickWindow.shown === shown) quickWindow.shown = undefined;
		};
	},
	quickMessageHide: () => quickWindow.hide(),
	quickMessageResize: (height: number) => quickWindow.resize(height),
};

/** Lets what the box said reach the main window. */
export async function settleQuickWindow(): Promise<void> {
	await act(async () => {
		for (let turn = 0; turn < 6; turn += 1) await Promise.resolve();
	});
}

/** The box's run, as it named itself to the main window. */
export function quickBoxRun(): string {
	return quickWindow.told[0]?.from ?? "";
}

/** What the box asked, without its run, leaving out that it opened or
 * closed. */
export function quickAsks(): QuickMessageAsk[] {
	return quickWindow.told
		.filter((intent) => intent.kind !== "opened" && intent.kind !== "closed")
		.map(({ from: _from, ...ask }) => ask as QuickMessageAsk);
}

/** The last thing the box told the main window. */
export function lastQuickKind(): QuickMessageIntent["kind"] | undefined {
	return quickWindow.told[quickWindow.told.length - 1]?.kind;
}

/** The main window answers with `state`. */
export async function answerQuickWindow(state: QuickMessageState): Promise<void> {
	await act(async () => {
		quickWindow.heard?.(state);
	});
}
