// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import {
	answerQuickWindow,
	focusQuickWindow,
	personInQuickBox,
	quickAsks,
	quickBoxRun,
	quickWindow,
	quickWindowSaysFocus,
	settleQuickWindow,
} from "@/test/quickMessageWindowFake";

vi.mock("@/lib/ipc/quickMessage", async () => (await import("@/test/quickMessageWindowFake")).fakeQuickMessageIpc);
vi.mock("@/lib/workspace/window/currentWindowFocus", async (importOriginal) => ({
	...(await importOriginal<object>()),
	...(await import("@/test/quickMessageWindowFake")).fakeWindowFocus,
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setTitle: async () => {} }) }));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<object>()),
	startWebviewKeyboardFocus: () => () => {},
}));
vi.mock("@/lib/quickMessage/quickMessageSettings", () => ({ readSavedSettings: async () => {} }));

const dictationIpc = vi.hoisted(() => ({
	recording: null as number | null,
	calls: [] as string[],
	startGate: null as { resolve(): void; reject(code: string): void } | null,
	holdStart: false,
	reset() {
		dictationIpc.recording = null;
		dictationIpc.calls.length = 0;
		dictationIpc.startGate = null;
		dictationIpc.holdStart = false;
	},
}));
vi.mock("@/lib/ipc/dictation", () => ({
	dictationStatus: async () => ({
		model: "ready",
		modelBytes: 1,
		onGraphicsChip: true,
		receivedBytes: 0,
		downloadFailure: null,
		recording: dictationIpc.recording,
		level: 0.4,
		ended: null,
	}),
	dictationModelDownload: async () => undefined,
	dictationStart: (turn: number) => {
		dictationIpc.calls.push("start");
		if (!dictationIpc.holdStart) {
			dictationIpc.recording = turn;
			return Promise.resolve();
		}
		return new Promise<void>((resolve, reject) => {
			dictationIpc.startGate = {
				resolve: () => {
					dictationIpc.recording = turn;
					resolve();
				},
				reject,
			};
		});
	},
	dictationCancel: async () => {
		dictationIpc.calls.push("cancel");
		dictationIpc.recording = null;
	},
	dictationFinish: async () => {
		dictationIpc.calls.push("finish");
		dictationIpc.recording = null;
		return { text: "hello from mic", language: "en" };
	},
}));

import { QuickMessageRoot } from "@/components/quickMessage/QuickMessageRoot";
import { useQuickMessageWindow } from "@/components/quickMessage/useQuickMessageWindow";

const lead: QuickRecipient = { id: "local\nlead", name: "lead", waits: false, kind: "message", files: true };
const docs: QuickRecipient = { id: "local\ndocs", name: "docs", waits: false, kind: "opensInDure", files: false };

let rev = 0;
const state = (more: Partial<QuickMessageState> = {}): QuickMessageState => {
	rev += 1;
	return {
		host: "host-1",
		rev,
		recipients: [lead, docs],
		chosen: lead.id,
		draft: { body: "", files: [], sending: false },
		applied: { from: quickBoxRun(), seq: 0 },
		...more,
	};
};

let visibility: DocumentVisibilityState = "visible";
/** Only the page is told that it is seen or not. */
async function isSeen(next: DocumentVisibilityState) {
	visibility = next;
	await act(async () => {
		document.dispatchEvent(new Event("visibilitychange"));
	});
	await settleQuickWindow();
}
/** The box shows or hides: on macOS the native side says that it hid. */
async function becomes(next: DocumentVisibilityState) {
	await isSeen(next);
	if (next === "visible") return;
	await act(async () => quickWindow.hidden?.());
	await settleQuickWindow();
}

/** The box drawn in a shown window that the system gave the focus. */
async function shownInFront() {
	render(<QuickMessageRoot />);
	await settleQuickWindow();
	await answerQuickWindow(state());
	await focusQuickWindow(true);
}

const field = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "lead" })) as HTMLTextAreaElement;
const search = () => screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") });
const kinds = () => quickWindow.told.map((intent) => intent.kind);
const wait = async (ms: number) => {
	await act(async () => {
		vi.advanceTimersByTime(ms);
	});
	await settleQuickWindow();
};

beforeEach(() => {
	rev = 0;
	visibility = "visible";
	vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
	quickWindow.reset();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
});

describe("the quick message box closes when its window loses the focus (#3098)", () => {
	// Off Linux, where a loss counts at once (on Linux: below).
	beforeEach(() => setDesktopPlatform("macos"));

	it("hides the one way Esc does once the focus goes, its words given to the main window first", async () => {
		await shownInFront();
		fireEvent.change(field(), { target: { value: "Half a thought" } });
		// Moving between the field and the list stays in the window.
		fireEvent.keyDown(field(), { key: "Tab" });
		act(() => search().focus());
		act(() => field().focus());
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await focusQuickWindow(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(quickAsks()).toEqual([expect.objectContaining({ kind: "write", to: lead.id, body: "Half a thought" })]);
		expect(kinds()[kinds().length - 1]).toBe("closed");
		// Shown again, the draft the main window kept is the box's.
		await becomes("hidden");
		await becomes("visible");
		await answerQuickWindow(state({ draft: { body: "Half a thought", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "Half a thought");
	});

	it("loses nothing while the system never gave it the focus, nor while it was hidden", async () => {
		setDesktopPlatform("windows");
		visibility = "hidden";
		render(<QuickMessageRoot />);
		await settleQuickWindow();
		// Built at the press: the focus came and went before it was shown.
		await focusQuickWindow(true);
		await focusQuickWindow(false);
		await becomes("visible");
		await answerQuickWindow(state());
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(kinds()).not.toContain("closed");
	});

	it("stays while its own file picker has the focus, whether a file was picked or not", async () => {
		await shownInFront();
		const picker = document.querySelector('input[type="file"]') as HTMLInputElement;
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		await focusQuickWindow(false);
		fireEvent(picker, new Event("cancel", { bubbles: true }));
		await focusQuickWindow(true);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		await focusQuickWindow(false);
		fireEvent.change(picker, { target: { files: [] } });
		await focusQuickWindow(true);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// Back from it, the box goes with the next loss.
		await focusQuickWindow(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("closes once a Send on its way is refused, the refusal kept for its next showing", async () => {
		await shownInFront();
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await focusQuickWindow(false);
		const sent = quickAsks().find((ask) => ask.kind === "send");
		const seq = sent?.kind === "send" ? sent.seq : 0;
		expect(seq).toBeGreaterThan(0);
		await answerQuickWindow(state({ draft: { body: "Ship it", files: [], sending: true }, applied: { from: quickBoxRun(), seq } }));
		expect(quickWindow.hide).not.toHaveBeenCalled();
		const refused = { body: "Ship it", files: [], sending: false, notice: { reason: "denied" } };
		await answerQuickWindow(state({ draft: refused, applied: { from: quickBoxRun(), seq } }));
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		await becomes("hidden");
		await becomes("visible");
		await answerQuickWindow(state({ draft: refused, applied: { from: quickBoxRun(), seq } }));
		expect(screen.getByRole("alert")).toBeTruthy();
		expect(field()).toHaveProperty("value", "Ship it");
	});

	it("leaves the hiding to the main window when a Send is taken", async () => {
		await shownInFront();
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		// The main window hides the box as the Send is taken: it loses the
		// focus before the page hears it is hidden.
		await focusQuickWindow(false);
		await becomes("hidden");
		expect(quickWindow.hide).not.toHaveBeenCalled();
	});

	it("leaves the hiding to the main window it asked to bring Dure forward", async () => {
		await shownInFront();
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "docs" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "openInDure", id: docs.id }]);
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await focusQuickWindow(true);
		fireEvent.change(search(), { target: { value: "nobody" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()[1]).toEqual({ kind: "newAgent" });
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
	});
});

describe("a Send that waits for a file or a picture is a Send on its way (#3098)", () => {
	beforeEach(() => setDesktopPlatform("macos"));

	/** The box's window alone, shown and in front, with what it gives the
	 * box: as the box tells it, in the order a browser runs things, where
	 * the end of a picture's taking is told before the Send it held goes. */
	async function windowInFront() {
		let hook: ReturnType<typeof useQuickMessageWindow> | undefined;
		function Window() {
			hook = useQuickMessageWindow("box-1");
			return null;
		}
		render(<Window />);
		await settleQuickWindow();
		await answerQuickWindow(state());
		await focusQuickWindow(true);
		return () => hook as ReturnType<typeof useQuickMessageWindow>;
	}

	it("does not close under it when the picture is in and the focus is lost, and closes once that Send will not go", async () => {
		const box = await windowInFront();
		act(() => box().taking(true));
		act(() => box().held(true));
		await focusQuickWindow(false);
		act(() => box().taking(false));
		expect(quickWindow.hide).not.toHaveBeenCalled();
		act(() => box().held(false));
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("does not close once that Send went into its mirror either, and closes when the Send is over", async () => {
		const box = await windowInFront();
		act(() => box().session.write("See this"));
		act(() => box().taking(true));
		act(() => box().held(true));
		await focusQuickWindow(false);
		act(() => box().taking(false));
		// The Send goes, and only then is its wait said to be over.
		act(() => {
			box().session.send();
			box().held(false);
		});
		await settleQuickWindow();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		const sent = quickAsks().find((ask) => ask.kind === "send");
		const seq = sent?.kind === "send" ? sent.seq : 0;
		expect(seq).toBeGreaterThan(0);
		const refused = { body: "See this", files: [], sending: false, notice: { reason: "denied" as const } };
		await answerQuickWindow(state({ draft: refused, applied: { from: quickBoxRun(), seq } }));
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("hidden with it, still takes a file in and tells the main window, and says it closed once that Send will not go", async () => {
		const box = await windowInFront();
		act(() => box().held(true));
		await becomes("hidden");
		expect(kinds()).not.toContain("closed");
		expect(box().takesIn()).toBe(true);
		act(() => {
			box().session.attach([{ fileName: "screen.png", mediaType: "image/png", bytes: 3, dataB64: "AQID" }]);
		});
		await settleQuickWindow();
		expect(quickAsks().map((ask) => ask.kind)).toEqual(["attach"]);
		act(() => box().held(false));
		await settleQuickWindow();
		expect(kinds()[kinds().length - 1]).toBe("closed");
		expect(box().takesIn()).toBe(false);
	});

	it("hidden with none, takes nothing more in", async () => {
		const box = await windowInFront();
		expect(box().takesIn()).toBe(true);
		await becomes("hidden");
		expect(kinds()[kinds().length - 1]).toBe("closed");
		expect(box().takesIn()).toBe(false);
	});
});

describe("on macOS, the native side says where the person is, not the box's window (#3098)", () => {
	beforeEach(() => setDesktopPlatform("macos"));

	it("stays when its window says it lost the focus, as it does when the emoji picker takes the keys", async () => {
		await shownInFront();
		await quickWindowSaysFocus(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
	});

	it("hides once the native side says the person left it", async () => {
		await shownInFront();
		await personInQuickBox(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(kinds()[kinds().length - 1]).toBe("closed");
	});

	it("hides for a person who was in it before its page listened, as in a box shown as it is built", async () => {
		quickWindow.personIn = true;
		render(<QuickMessageRoot />);
		await settleQuickWindow();
		await answerQuickWindow(state());
		await personInQuickBox(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("hides at once for a person who left before its page listened", async () => {
		quickWindow.personIn = false;
		render(<QuickMessageRoot />);
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("hides as it shows for a person who came into it and left before that", async () => {
		visibility = "hidden";
		render(<QuickMessageRoot />);
		await settleQuickWindow();
		await personInQuickBox(true);
		await personInQuickBox(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await becomes("visible");
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		// Shown again with the person in it, it stays.
		await becomes("hidden");
		await personInQuickBox(true);
		await becomes("visible");
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("stays while nobody has said where the person is", async () => {
		render(<QuickMessageRoot />);
		await settleQuickWindow();
		await answerQuickWindow(state());
		expect(quickWindow.hide).not.toHaveBeenCalled();
	});
});

describe("on macOS, a box that another window covers whole is shown all the same (#3098)", () => {
	// The page is told that it is not seen, as under the box's own file window.
	beforeEach(() => setDesktopPlatform("macos"));

	const picker = () => document.querySelector('input[type="file"]') as HTMLInputElement;
	const openings = () => quickWindow.told.flatMap((intent) => (intent.kind === "opened" ? [intent.opening] : []));
	const notes = { name: "notes.txt", type: "text/plain", size: 2, arrayBuffer: async () => new Uint8Array([1, 2]).buffer };
	async function underItsFileWindow() {
		await shownInFront();
		fireEvent.change(field(), { target: { value: "See these" } });
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		await isSeen("hidden");
	}
	async function choose() {
		await act(async () => {
			fireEvent.change(picker(), { target: { files: [notes] } });
		});
		await settleQuickWindow();
	}

	it("takes the file that is chosen before its page is seen again, in the same showing", async () => {
		await underItsFileWindow();
		await choose();
		await isSeen("visible");
		expect(quickAsks().filter((ask) => ask.kind === "attach")).toEqual([
			expect.objectContaining({ files: [expect.objectContaining({ fileName: "notes.txt" })] }),
		]);
		expect(screen.getByText("notes.txt")).toBeTruthy();
		expect(new Set(openings())).toEqual(new Set([1]));
		expect(kinds()).not.toContain("closed");
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await becomes("hidden");
		expect(kinds()[kinds().length - 1]).toBe("closed");
	});

	it("takes it also where a key reached the page before the file window did", async () => {
		await shownInFront();
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		fireEvent.keyDown(field(), { key: "n" });
		await isSeen("hidden");
		await choose();
		expect(quickAsks().map((ask) => ask.kind)).toEqual(["attach"]);
	});

	it("says it closed once the native side hid it under that window, its words first, and shows anew after", async () => {
		await underItsFileWindow();
		// The page hears no more of the hiding itself: it was not seen before.
		fireEvent(picker(), new Event("cancel", { bubbles: true }));
		await act(async () => quickWindow.hidden?.());
		await settleQuickWindow();
		expect(kinds().slice(-2)).toEqual(["write", "closed"]);
		await choose();
		expect(quickAsks().map((ask) => ask.kind)).toEqual(["write"]);
		await isSeen("visible");
		expect(Math.max(...openings())).toBe(2);
	});

	it("says it closed where the native side said that it hid before the page thought it shown", async () => {
		await shownInFront();
		await becomes("hidden");
		// The page is told late that it was seen, then that it is not.
		await isSeen("visible");
		expect(kinds()[kinds().length - 1]).toBe("opened");
		quickWindow.personIn = undefined;
		await isSeen("hidden");
		expect(kinds()[kinds().length - 1]).toBe("closed");
	});

	it("is shown when it hid and shows again before its page is told that it is not seen", async () => {
		await shownInFront();
		await act(async () => {
			quickWindow.hidden?.();
			quickWindow.shown?.();
		});
		await isSeen("hidden");
		await isSeen("visible");
		expect(Math.max(...openings())).toBe(2);
		expect(kinds().filter((kind) => kind === "closed")).toHaveLength(1);
		expect(kinds()[kinds().length - 1]).toBe("opened");
	});
});

describe("on Linux, a key another program holds system-wide leaves the box open (#3098)", () => {
	beforeEach(() => {
		setDesktopPlatform("linux");
		vi.useFakeTimers();
	});

	it("hides nothing and tells the main window nothing when the focus comes back within 200 ms", async () => {
		await shownInFront();
		const said = quickWindow.told.length;
		await focusQuickWindow(false);
		await wait(150);
		await focusQuickWindow(true);
		await wait(1_000);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(quickWindow.told.slice(said).filter((intent) => intent.kind !== "opened")).toEqual([]);
	});

	it("hides once when the focus stays away", async () => {
		await shownInFront();
		await focusQuickWindow(false);
		await wait(199);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await wait(1);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(kinds()[kinds().length - 1]).toBe("closed");
		await wait(1_000);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("does nothing for a loss still waiting when the box is gone", async () => {
		await shownInFront();
		await focusQuickWindow(false);
		cleanup();
		await wait(1_000);
		expect(quickWindow.hide).not.toHaveBeenCalled();
	});

	it("stays when it is shown again right after it closed, whichever came first, the loss or the closing", async () => {
		await shownInFront();
		// Closed as Esc closes it: hidden, and then its window loses the focus.
		await becomes("hidden");
		await focusQuickWindow(false);
		await wait(100);
		await becomes("visible");
		// 250 ms after that loss, its key still held: the focus is not back yet.
		await wait(150);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await focusQuickWindow(true);

		// Closed by the key again: the loss first, the closing within its wait.
		await focusQuickWindow(false);
		await wait(50);
		await becomes("hidden");
		await wait(50);
		await becomes("visible");
		await wait(150);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await focusQuickWindow(true);
		await wait(1_000);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// It still closes for a loss that lasts.
		await focusQuickWindow(false);
		await wait(200);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("takes the focus back once its file picker says what was picked, or that nothing was", async () => {
		await shownInFront();
		const picker = document.querySelector('input[type="file"]') as HTMLInputElement;
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		await focusQuickWindow(false);
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();
		fireEvent(picker, new Event("cancel", { bubbles: true }));
		expect(quickWindow.takeFocus).toHaveBeenCalledTimes(1);
		await focusQuickWindow(true);
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		await focusQuickWindow(false);
		fireEvent.change(picker, { target: { files: [] } });
		expect(quickWindow.takeFocus).toHaveBeenCalledTimes(2);
		// The window manager gives the focus back as asked: the box stays.
		await focusQuickWindow(true);
		await wait(1_000);
		expect(quickWindow.hide).not.toHaveBeenCalled();
	});
});

describe("off Linux, the box's window is left to the system (#3098)", () => {
	it.each(["macos", "windows"] as const)("on %s, hides at once when the focus goes", async (desktop) => {
		setDesktopPlatform(desktop);
		await shownInFront();
		await focusQuickWindow(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it.each(["macos", "windows"] as const)("on %s, asks for no focus after its file picker", async (desktop) => {
		setDesktopPlatform(desktop);
		await shownInFront();
		const picker = document.querySelector('input[type="file"]') as HTMLInputElement;
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		await focusQuickWindow(false);
		fireEvent(picker, new Event("cancel", { bubbles: true }));
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.attach") }));
		fireEvent.change(picker, { target: { files: [] } });
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();
	});
});

describe("dictation opening in the quick message box (#4878)", () => {
	const mic = () => document.querySelector<HTMLButtonElement>('[data-slot="chat-composer-dictation"]') as HTMLButtonElement;

	beforeEach(() => {
		setDesktopPlatform("macos");
		dictationIpc.reset();
		Object.assign(globalThis, { __TAURI_INTERNALS__: {} });
	});

	afterEach(() => {
		Reflect.deleteProperty(globalThis, "__TAURI_INTERNALS__");
	});

	it("stays open on macOS when the microphone permission prompt takes focus while opening, never calls setFocus, and hides on a later focus loss", async () => {
		dictationIpc.holdStart = true;
		await shownInFront();
		fireEvent.click(mic());
		await settleQuickWindow();
		expect(dictationIpc.calls).toEqual(["start"]);
		// The system permission prompt takes focus away from the panel.
		await personInQuickBox(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// Allow: Rust reclaims panel keys (personIn = true) before dictation_start resolves,
		// even if the in-box(true) event has not arrived in JS yet.
		quickWindow.personIn = true;
		await act(async () => dictationIpc.startGate?.resolve());
		await settleQuickWindow();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();
		expect(mic().getAttribute("aria-pressed")).toBe("true");
		// A later real focus loss hides the box normally.
		await personInQuickBox(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("stays open on macOS after Don't Allow when Rust reclaimed keys before the in-box(true) event arrives", async () => {
		dictationIpc.holdStart = true;
		await shownInFront();
		fireEvent.click(mic());
		await settleQuickWindow();
		await personInQuickBox(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// Rust's finish_dictation_opening set away = false (personIn = true) before returning Err.
		quickWindow.personIn = true;
		await act(async () => dictationIpc.startGate?.reject("microphone_not_allowed"));
		await settleQuickWindow();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();
		// A later real focus loss hides the box normally.
		await personInQuickBox(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("hides on macOS when the person left right after Allow before JS resumed, and when opening fails while away", async () => {
		// Allow + fast leave in the gap: Rust already has away = true (personIn = false).
		dictationIpc.holdStart = true;
		await shownInFront();
		fireEvent.click(mic());
		await settleQuickWindow();
		await personInQuickBox(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await act(async () => dictationIpc.startGate?.resolve());
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();

		// Opening timeout/failure while away (Rust kept away = true): hides cleanly.
		cleanup();
		quickWindow.reset();
		dictationIpc.reset();
		dictationIpc.holdStart = true;
		await shownInFront();
		fireEvent.click(mic());
		await settleQuickWindow();
		await personInQuickBox(false);
		await act(async () => dictationIpc.startGate?.reject("microphone_unavailable"));
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();
	});

	it("reclaims window focus on Allow off macOS only once picture taking is not active", async () => {
		setDesktopPlatform("windows");
		quickWindow.picture.of = { kind: "window", app: "Notes" };
		let finishPicture: () => void = () => {};
		quickWindow.picture.take.mockReturnValueOnce(
			new Promise((resolve) => {
				finishPicture = () => resolve("failed");
			}),
		);
		dictationIpc.holdStart = true;
		await shownInFront();
		// Start taking a picture, then start opening the microphone.
		fireEvent.click(screen.getByRole("button", { name: t("app.quickMessage.picture.ofApp", { app: "Notes" }) }));
		await settleQuickWindow();
		fireEvent.click(mic());
		await settleQuickWindow();
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// Allow resolves while picture taking is still active: must not steal focus yet.
		await act(async () => dictationIpc.startGate?.resolve());
		await settleQuickWindow();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(quickWindow.takeFocus).not.toHaveBeenCalled();
		// Once picture taking finishes, focus is reclaimed instead of closing the recording.
		await act(async () => finishPicture());
		await settleQuickWindow();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(quickWindow.takeFocus).toHaveBeenCalledTimes(1);
		await focusQuickWindow(true);
		await focusQuickWindow(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});
});
