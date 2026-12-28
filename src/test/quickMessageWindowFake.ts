// The quick message box's window (#3098) over a made-up main window and
// native side: test files mock @/lib/ipc/quickMessage with
// `fakeQuickMessageIpc`, then read what the box said in `quickWindow.told`
// and answer it with `answerQuickWindow`. Those that mock the window's
// focus (@/lib/workspace/window/currentWindowFocus) with `fakeWindowFocus`
// move it with `focusQuickWindow`, which also says so as the native side
// does on macOS.
import { act } from "@testing-library/react";
import { vi } from "vitest";
import type { QuickPicture, QuickPictureOf, QuickPictureRefusal } from "@/lib/quickMessage/quickMessagePicture";
import type {
	QuickMessageAsk,
	QuickMessageIntent,
	QuickMessageState,
	QuickOpening,
} from "@/lib/quickMessage/quickMessageProtocol";

export const quickWindow = {
	/** What the box told the main window, in order. */
	told: [] as QuickMessageIntent[],
	heard: undefined as ((state: QuickMessageState) => void) | undefined,
	shown: undefined as (() => void) | undefined,
	/** The native side says it hid the box; heard on macOS alone. */
	hidden: undefined as (() => void) | undefined,
	hide: vi.fn(async () => {}),
	resize: vi.fn(async (_height: number) => {}),
	/** The box asked for the focus for its own window. */
	takeFocus: vi.fn(async () => {}),
	/** Whether the box's window has the focus, and who hears it change. */
	focused: false,
	focusHeard: new Set<(focused: boolean) => void>(),
	/** Whether the person is in the box or left it, as the native side
	 * answers a page that starts to listen, and who hears it change. None: the
	 * box is not on screen. */
	personIn: undefined as boolean | undefined,
	inBoxHeard: new Set<(inBox: boolean) => void>(),
	/** The system's part of the box's picture: what a press would take (none:
	 * this system takes no picture), what a taking answers, and whether the
	 * system allows it once asked. */
	picture: {
		of: null as QuickPictureOf | null,
		target: vi.fn(async (): Promise<QuickPictureOf | null> => null),
		take: vi.fn(async (): Promise<QuickPicture | QuickPictureRefusal> => "failed"),
		ask: vi.fn(async () => false),
		openSettings: vi.fn(),
	},
	reset() {
		quickWindow.picture.of = null;
		quickWindow.picture.target.mockReset().mockImplementation(async () => quickWindow.picture.of);
		quickWindow.picture.take.mockReset().mockResolvedValue("failed");
		quickWindow.picture.ask.mockReset().mockResolvedValue(false);
		quickWindow.picture.openSettings.mockReset();
		quickWindow.told.length = 0;
		quickWindow.heard = undefined;
		quickWindow.shown = undefined;
		quickWindow.hidden = undefined;
		quickWindow.focused = false;
		quickWindow.focusHeard.clear();
		quickWindow.personIn = undefined;
		quickWindow.inBoxHeard.clear();
		quickWindow.hide.mockClear();
		quickWindow.resize.mockClear();
		quickWindow.takeFocus.mockClear();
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
	onQuickMessageHidden: async (hidden: () => void) => {
		quickWindow.hidden = hidden;
		return () => {
			if (quickWindow.hidden === hidden) quickWindow.hidden = undefined;
		};
	},
	onQuickMessageInBox: async (heard: (inBox: boolean) => void) => {
		quickWindow.inBoxHeard.add(heard);
		// The answer comes from the native side, never within the asking.
		await Promise.resolve();
		if (quickWindow.personIn !== undefined) heard(quickWindow.personIn);
		return () => {
			quickWindow.inBoxHeard.delete(heard);
		};
	},
	quickMessageHide: () => quickWindow.hide(),
	quickMessageInBox: async (): Promise<boolean | null | undefined> =>
		quickWindow.personIn === undefined ? null : quickWindow.personIn,
	quickMessageOnScreen: async () => quickWindow.personIn !== undefined,
	quickMessageResize: (height: number) => quickWindow.resize(height),
	quickMessageTakeFocus: () => quickWindow.takeFocus(),
	quickMessagePicture: {
		target: () => quickWindow.picture.target(),
		take: () => quickWindow.picture.take(),
		ask: () => quickWindow.picture.ask(),
		openSettings: () => quickWindow.picture.openSettings(),
	},
};

export const fakeWindowFocus = {
	subscribeCurrentWindowFocus: (heard: (focused: boolean) => void) => {
		quickWindow.focusHeard.add(heard);
		heard(quickWindow.focused);
		return () => {
			quickWindow.focusHeard.delete(heard);
		};
	},
};

/** The box's window takes or loses the focus, and the native side says the
 * same of the person. */
export async function focusQuickWindow(focused: boolean): Promise<void> {
	quickWindow.focused = focused;
	quickWindow.personIn = focused;
	await act(async () => {
		for (const heard of [...quickWindow.focusHeard, ...quickWindow.inBoxHeard]) heard(focused);
	});
	await settleQuickWindow();
}

/** Only the box's window says it took or lost the focus. */
export async function quickWindowSaysFocus(focused: boolean): Promise<void> {
	await act(async () => {
		for (const heard of [...quickWindow.focusHeard]) heard(focused);
	});
	await settleQuickWindow();
}

/** Only the native side says the person came into the box or left it. */
export async function personInQuickBox(inBox: boolean): Promise<void> {
	quickWindow.personIn = inBox;
	await act(async () => {
		for (const heard of [...quickWindow.inBoxHeard]) heard(inBox);
	});
	await settleQuickWindow();
}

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

/** What the box asked, without its run and the state it asked on, leaving
 * out that it opened or closed. */
export function quickAsks(): QuickMessageAsk[] {
	return quickWindow.told
		.filter((intent) => intent.kind !== "opened" && intent.kind !== "closed")
		.map(({ from: _from, on: _on, ...ask }) => ask as QuickMessageAsk);
}

/** The state each thing the box asked was done on, in order: its number,
 * or its run and number where the run is not `host-1`. */
export function quickAskedOn(): (number | string)[] {
	return quickWindow.told
		.filter((intent) => intent.kind !== "opened" && intent.kind !== "closed")
		.map(({ on }) => (on.host === "host-1" ? on.rev : `${on.host}:${on.rev}`));
}

/** The last thing the box told the main window. */
export function lastQuickKind(): QuickMessageIntent["kind"] | undefined {
	return quickWindow.told[quickWindow.told.length - 1]?.kind;
}

/** The showing the box last said it opened for, as the main window names it
 * in its states; none before the box said so. */
export function quickOpening(): QuickOpening | undefined {
	for (let at = quickWindow.told.length - 1; at >= 0; at -= 1) {
		const intent = quickWindow.told[at];
		if (intent?.kind === "opened") return { from: intent.from, count: intent.opening };
	}
	return undefined;
}

/** The main window answers with `state`, once it heard what the box said so
 * far: for the showing the box last said it opened for, unless `state`
 * names one itself. */
export async function answerQuickWindow(state: QuickMessageState): Promise<void> {
	await settleQuickWindow();
	await act(async () => {
		const opening = quickOpening();
		quickWindow.heard?.({ ...(opening ? { opening } : {}), ...state });
	});
}
