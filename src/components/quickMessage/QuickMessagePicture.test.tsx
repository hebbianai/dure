// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import {
	boxPictures,
	type QuickPicture,
	type QuickPictureOf,
	type QuickPictureRefusal,
} from "@/lib/quickMessage/quickMessagePicture";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import {
	answerQuickWindow,
	focusQuickWindow,
	lastQuickKind,
	quickAsks,
	quickBoxRun,
	quickWindow,
	settleQuickWindow,
} from "@/test/quickMessageWindowFake";
import { pastedFile, webkitClipboard } from "@/test/webkitPaste";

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

import { QuickMessageRoot } from "@/components/quickMessage/QuickMessageRoot";
import { buttonDisabled } from "@/qa/buttonDisabled";

const lead: QuickRecipient = { id: "local\nlead", name: "lead", waits: false, kind: "message", files: true };
const fixer: QuickRecipient = { id: "local\nfixer", name: "fixer", waits: false, kind: "message", files: true };
const reader: QuickRecipient = { id: "local\nreader", name: "reader", waits: false, kind: "message", files: false };

let rev = 0;
const state = (more: Partial<QuickMessageState> = {}): QuickMessageState => {
	rev += 1;
	return {
		host: "host-1",
		rev,
		recipients: [lead, fixer, reader],
		chosen: lead.id,
		draft: { body: "", files: [], sending: false },
		applied: { from: quickBoxRun(), seq: 0 },
		...more,
	};
};

async function show(first: QuickMessageState = state()) {
	render(<QuickMessageRoot />);
	await settleQuickWindow();
	await answerQuickWindow({ ...first, applied: { ...first.applied, from: first.applied.from || quickBoxRun() } });
}

const timetable = { kind: "window", app: "Timetable" } as const;
const taken: QuickPicture = { pngB64: "AQID", width: 1200, height: 800, of: timetable };
const ofTimetable = () => t("app.quickMessage.picture.ofApp", { app: "Timetable" });
const button = (name = ofTimetable()) => screen.getByRole("button", { name }) as HTMLButtonElement;
const field = (name = "lead") =>
	screen.getByPlaceholderText(t("team.composer.placeholder", { name })) as HTMLTextAreaElement;
const said = () => screen.queryByRole("status")?.textContent ?? "";
const press = async (name?: string) => {
	fireEvent.click(button(name));
	await settleQuickWindow();
};
/** A taking that answers when the test says so. */
function slowTake() {
	let answer: (taken: QuickPicture | QuickPictureRefusal) => void = () => {};
	quickWindow.picture.take.mockReturnValueOnce(
		new Promise((resolve) => {
			answer = resolve;
		}),
	);
	return async (with_: QuickPicture | QuickPictureRefusal) => {
		await act(async () => answer(with_));
		await settleQuickWindow();
	};
}

/** A file pasted into the field whose reading ends when the test says so:
 * read, or not readable after all. */
function slowPaste() {
	let read: (bytes: ArrayBuffer) => void = () => {};
	let fail: (why: Error) => void = () => {};
	const arrayBuffer = () =>
		new Promise<ArrayBuffer>((resolve, reject) => {
			read = resolve;
			fail = reject;
		});
	const slow = { name: "notes.txt", type: "text/plain", size: 3, arrayBuffer };
	fireEvent.paste(field(), { clipboardData: webkitClipboard({ files: [slow] }) });
	return async (unreadable?: Error) => {
		await act(async () => (unreadable ? fail(unreadable) : read(new Uint8Array([1, 2, 3]).buffer)));
		await settleQuickWindow();
	};
}
/** Time passes, by the test's own clock. */
const wait = async (ms: number) => {
	await act(async () => {
		vi.advanceTimersByTime(ms);
	});
	await settleQuickWindow();
};
/** All the box told the main window, by kind. */
const told = () => quickWindow.told.map((intent) => intent.kind);
/** The box told of one file and then of one Send: that Send's number. */
function sentWithItsFile(): number {
	const kinds = quickAsks().map((ask) => ask.kind);
	expect(kinds.filter((kind) => kind === "attach" || kind === "send")).toEqual(["attach", "send"]);
	const sent = quickAsks().find((ask) => ask.kind === "send");
	return sent?.kind === "send" ? sent.seq : 0;
}

/** The box hides, or shows again: on macOS the native side says that it hid. */
let visibility: DocumentVisibilityState = "visible";
async function becomes(next: DocumentVisibilityState) {
	visibility = next;
	await act(async () => {
		document.dispatchEvent(new Event("visibilitychange"));
		if (next === "hidden") quickWindow.hidden?.();
	});
	await settleQuickWindow();
}

beforeEach(() => {
	rev = 0;
	visibility = "visible";
	vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
	quickWindow.reset();
	quickWindow.picture.of = timetable;
	// Where a loss of the window's focus counts at once.
	setDesktopPlatform("macos");
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
});

describe("the quick message box's picture (#3098)", () => {
	it("offers none where the system takes none, nor for one who takes no files", async () => {
		const buttons = () => document.querySelectorAll('[data-slot="quick-message"] form button').length;
		quickWindow.picture.of = null;
		await show();
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toBeTruthy();
		const without = buttons();
		cleanup();
		// Where it takes one, the button is one more.
		quickWindow.picture.of = timetable;
		await show();
		expect(button()).toBeTruthy();
		expect(buttons()).toBe(without + 1);
		cleanup();
		// One who takes no files: neither the paperclip nor the picture.
		await show(state({ chosen: reader.id }));
		expect(screen.queryByRole("button", { name: t("team.composer.attach") })).toBeNull();
		expect(buttons()).toBe(without - 1);
	});

	it("names what a press takes before the press: the window in front by its app, a window with no app named, or the screen", async () => {
		await show();
		expect(button()).toBeTruthy();
		// Another window is in front by the time the pointer comes to it.
		quickWindow.picture.of = { kind: "window", app: "" };
		fireEvent.pointerEnter(button());
		await settleQuickWindow();
		expect(button(t("app.quickMessage.picture.ofWindow"))).toBeTruthy();
		// No window is: the keys come to the button.
		quickWindow.picture.of = { kind: "screen" };
		fireEvent.focus(button(t("app.quickMessage.picture.ofWindow")));
		await settleQuickWindow();
		expect(button(t("app.quickMessage.picture.ofScreen"))).toBeTruthy();
		// Nothing was taken or asked of the system for a name.
		expect(quickWindow.picture.take).not.toHaveBeenCalled();
		expect(quickWindow.picture.ask).not.toHaveBeenCalled();
	});

	it("keeps the newer name where an older question is answered after it", async () => {
		quickWindow.picture.of = timetable;
		await show();
		const asked: ((of: QuickPictureOf) => void)[] = [];
		quickWindow.picture.target.mockImplementation(() => new Promise((resolve) => asked.push(resolve)));
		const ofApp = (app: string) => t("app.quickMessage.picture.ofApp", { app });
		const answer = (which: number, app: string) => act(async () => asked[which]({ kind: "window", app }));
		fireEvent.pointerEnter(button());
		fireEvent.focus(button());
		expect(asked).toHaveLength(2);
		await answer(1, "Notes");
		expect(button(ofApp("Notes"))).toBeTruthy();
		await answer(0, "Sketches");
		expect(button(ofApp("Notes"))).toBeTruthy();
		// The next question is answered as ever.
		fireEvent.pointerEnter(button(ofApp("Notes")));
		await answer(2, "Sketches");
		expect(button(ofApp("Sketches"))).toBeTruthy();
	});

	it("puts the picture in the draft at one press, as a file named by its time, and gives the field the keys again", async () => {
		await show();
		quickWindow.picture.take.mockResolvedValueOnce(taken);
		act(() => button().focus());
		await press();
		expect(quickAsks()).toEqual([
			{
				kind: "attach",
				seq: 1,
				to: lead.id,
				files: [
					{
						id: expect.any(String),
						fileName: expect.stringMatching(/^screen-\d{4}-\d{2}-\d{2}-\d{6}\.png$/),
						mediaType: "image/png",
						bytes: 3,
						dataB64: "AQID",
					},
				],
			},
		]);
		expect(said()).toBe("");
		expect(quickWindow.picture.ask).not.toHaveBeenCalled();
		expect(document.activeElement).toBe(field());
	});

	it("asks the system only at the person's press on the line that says it will, and attaches nothing it has not allowed", async () => {
		await show();
		quickWindow.picture.take.mockResolvedValueOnce("notAsked").mockResolvedValue("notAllowed");
		await press();
		expect(said()).toContain(t("app.quickMessage.picture.notAsked"));
		expect(quickWindow.picture.ask).not.toHaveBeenCalled();
		// The person goes on; the system shows its own window, or nothing more.
		fireEvent.click(screen.getByRole("button", { name: t("app.quickMessage.picture.continue") }));
		await settleQuickWindow();
		expect(quickWindow.picture.ask).toHaveBeenCalledTimes(1);
		expect(said()).toContain(t("app.quickMessage.picture.notAllowed"));
		// No picture is tried while the system may be asking.
		expect(quickWindow.picture.take).toHaveBeenCalledTimes(1);
		fireEvent.click(screen.getByRole("button", { name: t("app.quickMessage.picture.openSystemSettings") }));
		expect(quickWindow.picture.openSettings).toHaveBeenCalledTimes(1);
		// The next press tries, and says where to turn it on: the system was asked.
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(said()).toBe("");
		await press();
		expect(quickWindow.picture.take).toHaveBeenCalledTimes(2);
		expect(said()).toContain(t("app.quickMessage.picture.notAllowed"));
		expect(quickWindow.picture.ask).toHaveBeenCalledTimes(1);
		expect(quickAsks()).toEqual([]);
	});

	it("takes the picture the press was for where the system had allowed it already", async () => {
		await show();
		quickWindow.picture.take.mockResolvedValueOnce("notAsked").mockResolvedValueOnce(taken);
		quickWindow.picture.ask.mockResolvedValueOnce(true);
		await press();
		fireEvent.click(screen.getByRole("button", { name: t("app.quickMessage.picture.continue") }));
		await settleQuickWindow();
		expect(said()).toBe("");
		expect(quickAsks()).toMatchObject([{ kind: "attach", to: lead.id, files: [{ dataB64: "AQID" }] }]);
	});

	it("takes the picture at the next press once the person has turned it on, the app still running", async () => {
		await show();
		// The system was asked, and the person turned it on in its settings.
		quickWindow.picture.take.mockResolvedValueOnce("notAllowed").mockResolvedValueOnce(taken);
		await press();
		expect(said()).toContain(t("app.quickMessage.picture.notAllowed"));
		await press();
		expect(said()).toBe("");
		expect(quickWindow.picture.ask).not.toHaveBeenCalled();
		expect(quickAsks()).toMatchObject([{ kind: "attach", to: lead.id, files: [{ dataB64: "AQID" }] }]);
	});

	it("says that a picture could not be taken, with nothing to press but its close", async () => {
		await show();
		await press();
		expect(said()).toContain(t("app.quickMessage.picture.failed"));
		expect(screen.queryByRole("button", { name: t("app.quickMessage.picture.continue") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("app.quickMessage.picture.openSystemSettings") })).toBeNull();
		// The next showing says nothing of it.
		await act(async () => quickWindow.shown?.());
		await act(async () => quickWindow.shown?.());
		await settleQuickWindow();
		expect(said()).toBe("");
	});

	it("takes one picture at a time, and leaves a picture out of the draft of one the person chose meanwhile", async () => {
		await show();
		const answer = slowTake();
		await press();
		expect(button().getAttribute("aria-disabled")).toBe("true");
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.click(screen.getByRole("option", { name: /fixer/ }));
		await answerQuickWindow(state({ chosen: fixer.id, applied: { from: quickBoxRun(), seq: 1 } }));
		await answer(taken);
		expect(quickWindow.picture.take).toHaveBeenCalledTimes(1);
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: fixer.id }]);
		expect(buttonDisabled(button())).toBe(false);
	});

	it("holds a Send pressed while the picture is taken, and sends it with the picture", async () => {
		await show();
		fireEvent.change(field(), { target: { value: "See this" } });
		const answer = slowTake();
		await press();
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("send");
		await answer(taken);
		const kinds = quickAsks().map((ask) => ask.kind);
		expect(kinds).toContain("attach");
		expect(kinds.indexOf("attach")).toBeLessThan(kinds.indexOf("send"));
		expect(kinds.filter((kind) => kind === "send")).toHaveLength(1);
	});

	it("sends nothing by itself where the picture a Send waited for was not taken", async () => {
		await show();
		fireEvent.change(field(), { target: { value: "See this" } });
		const answer = slowTake();
		await press();
		fireEvent.keyDown(field(), { key: "Enter" });
		await answer("failed");
		expect(said()).toContain(t("app.quickMessage.picture.failed"));
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("send");
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("attach");
		// The words are still the person's to send.
		expect(field().value).toBe("See this");
		expect(field()).toHaveProperty("readOnly", false);
	});

	it("takes no picture into the draft of a box the person closed meanwhile", async () => {
		await show();
		const answer = slowTake();
		await press();
		// Closed by the key that summons it, or by Esc.
		await becomes("hidden");
		expect(lastQuickKind()).toBe("closed");
		await answer(taken);
		// Shown again, before the main window answered: it shows no file the
		// main window never heard of,
		await becomes("visible");
		expect(screen.queryByRole("img")).toBeNull();
		expect(screen.queryByText(/^screen-/)).toBeNull();
		// and its draft is the one the main window has: what is typed stands.
		fireEvent.change(field(), { target: { value: "Typed at once" } });
		await answerQuickWindow(state());
		expect(field().value).toBe("Typed at once");
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("attach");
	});

	it("takes no file into the draft of a box the person closed while it was read", async () => {
		await show();
		const read = slowPaste();
		await becomes("hidden");
		await read();
		await becomes("visible");
		expect(screen.queryByText("notes.txt")).toBeNull();
		fireEvent.change(field(), { target: { value: "Typed at once" } });
		await answerQuickWindow(state());
		expect(field().value).toBe("Typed at once");
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("attach");
		// Read with the box on screen, the same file goes in.
		fireEvent.paste(field(), { clipboardData: webkitClipboard({ files: [pastedFile("notes.txt", "text/plain", [1, 2, 3])] }) });
		await act(async () => {});
		await settleQuickWindow();
		expect(quickAsks().map((ask) => ask.kind)).toContain("attach");
		expect(screen.getByText("notes.txt")).toBeTruthy();
	});

	// The same with a picture is the window hook's own test: the renderer
	// of these tests ends a picture's taking in another order than a browser.
	it("still sends an Enter pressed while a file is read where its window lost the focus meanwhile: with the file, the box there until that Send is over", async () => {
		await show();
		await focusQuickWindow(true);
		fireEvent.change(field(), { target: { value: "See this" } });
		const read = slowPaste();
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// Nor does a state of the main window close it: that Send has yet to go.
		await answerQuickWindow(state());
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await read();
		const seq = sentWithItsFile();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// Taken in hand, it is still on its way; refused, the box closes.
		const draft = { body: "See this", files: [], sending: true };
		await answerQuickWindow(state({ draft, applied: { from: quickBoxRun(), seq } }));
		expect(quickWindow.hide).not.toHaveBeenCalled();
		const refused = { ...draft, sending: false, notice: { reason: "denied" as const } };
		await answerQuickWindow(state({ draft: refused, applied: { from: quickBoxRun(), seq } }));
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});

	it("closes a box that lost the focus once the file its Send waited for could not be read, the words still the draft's", async () => {
		await show();
		await focusQuickWindow(true);
		fireEvent.change(field(), { target: { value: "See this" } });
		const read = slowPaste();
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await read(new Error("gone"));
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("send");
		expect(quickAsks()).toContainEqual(expect.objectContaining({ kind: "write", body: "See this" }));
	});

	it.each(["the picture is taken", "a file is read"] as const)("still sends an Enter pressed while %s where the person closed the box meanwhile: hidden, it takes that in, sends, and says only then that it closed", async (what) => {
		await show();
		fireEvent.change(field(), { target: { value: "See this" } });
		const picture = what === "the picture is taken";
		const answer = picture ? slowTake() : undefined;
		if (picture) await press();
		const read = picture ? undefined : slowPaste();
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await becomes("hidden");
		expect(told()).not.toContain("closed");
		// A state of the main window meanwhile ends nothing: that Send has
		// yet to go.
		await answerQuickWindow(state());
		expect(told()).not.toContain("closed");
		await answer?.(taken);
		await read?.();
		const seq = sentWithItsFile();
		expect(told()).not.toContain("closed");
		// Over, sent or not: now it closed.
		const refused = { body: "See this", files: [], sending: false, notice: { reason: "denied" as const } };
		await answerQuickWindow(state({ draft: refused, applied: { from: quickBoxRun(), seq } }));
		expect(lastQuickKind()).toBe("closed");
	});

	it("asks again for an answer to a Send it held while hidden, as for any Send, and never sends twice", async () => {
		vi.useFakeTimers();
		await show();
		fireEvent.change(field(), { target: { value: "See this" } });
		const read = slowPaste();
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await becomes("hidden");
		// The file takes its time.
		await wait(3_000);
		await read();
		sentWithItsFile();
		// Nothing answers that Send.
		const opened = () => told().filter((kind) => kind === "opened").length;
		const before = opened();
		await wait(3_000);
		expect(opened()).toBeGreaterThan(before);
		expect(quickAsks().filter((ask) => ask.kind === "send")).toHaveLength(1);
		expect(told()).not.toContain("closed");
	});

	it("says it closed once the picture a hidden box's Send waited for was not taken, and sends nothing", async () => {
		await show();
		fireEvent.change(field(), { target: { value: "See this" } });
		const answer = slowTake();
		await press();
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await becomes("hidden");
		expect(told()).not.toContain("closed");
		await answer("failed");
		expect(lastQuickKind()).toBe("closed");
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("send");
	});

	it("shows an image file it holds a small picture of as itself, by its name, and lets that go with the file", async () => {
		boxPictures.keep("file-1", "data:image/png;base64,AQID");
		const files = [
			{ id: "file-1", fileName: "screen-2026-12-23-170409.png", mediaType: "image/png", bytes: 3 },
			{ id: "file-2", fileName: "notes.txt", mediaType: "text/plain", bytes: 4 },
		];
		await show(state({ draft: { body: "", files, sending: false } }));
		const shot = screen.getByRole("img", { name: "screen-2026-12-23-170409.png" });
		expect(shot.getAttribute("src")).toBe("data:image/png;base64,AQID");
		expect(screen.queryByText("screen-2026-12-23-170409.png")).toBeNull();
		expect(screen.getByText("notes.txt")).toBeTruthy();
		const [first] = screen.getAllByRole("button", { name: t("agents.chat.attachmentRemove") });
		fireEvent.click(first as HTMLElement);
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "detach", to: lead.id, id: "file-1" }]);
		expect(boxPictures.of("file-1")).toBeUndefined();
	});

	it("stays open while the picture is taken though its window loses the focus, and closes with the picture in the draft", async () => {
		await show();
		await focusQuickWindow(true);
		const answer = slowTake();
		await press();
		// The system draws or asks something over the box.
		await focusQuickWindow(false);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await answer(taken);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		const kinds = quickWindow.told.map((intent) => intent.kind);
		expect(kinds.indexOf("attach")).toBeGreaterThan(-1);
		expect(kinds.indexOf("attach")).toBeLessThan(kinds.lastIndexOf("closed"));
	});

	it("stays open after a picture it took with the focus kept, and closes on the next loss", async () => {
		await show();
		await focusQuickWindow(true);
		quickWindow.picture.take.mockResolvedValueOnce(taken);
		await press();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		await focusQuickWindow(false);
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
	});
});
