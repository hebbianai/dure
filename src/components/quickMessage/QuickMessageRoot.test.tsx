// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import {
	answerQuickWindow,
	lastQuickKind,
	quickAskedOn,
	quickOpening,
	quickAsks,
	quickBoxRun,
	quickWindow,
	settleQuickWindow,
} from "@/test/quickMessageWindowFake";

import { webkitClipboard } from "@/test/webkitPaste";

const language = vi.hoisted(() => ({ value: "en", changed: new Set<() => void>() }));

vi.mock("@/lib/ipc/quickMessage", async () => (await import("@/test/quickMessageWindowFake")).fakeQuickMessageIpc);
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setTitle: async () => {} }) }));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<object>()),
	startWebviewKeyboardFocus: () => () => {},
}));
vi.mock("@/lib/quickMessage/quickMessageSettings", () => ({ readSavedSettings: async () => {} }));
// A language that loads after the box is drawn draws it again.
vi.mock("@/components/settings/useAppLanguage", async () => {
	const { useSyncExternalStore } = await import("react");
	return {
		useAppLanguage: () =>
			useSyncExternalStore(
				(changed) => {
					language.changed.add(changed);
					return () => language.changed.delete(changed);
				},
				() => language.value,
			),
	};
});

import { QuickMessageRoot } from "@/components/quickMessage/QuickMessageRoot";
import { buttonDisabled } from "@/qa/buttonDisabled";

const lead: QuickRecipient = { id: "local\nlead", name: "lead", waits: false, kind: "message", files: true };
const fixer: QuickRecipient = { id: "local\nfixer", name: "fixer", waits: false, kind: "message", files: true };

let rev = 0;
const nextRev = () => {
	rev += 1;
	return rev;
};
const state = (more: Partial<QuickMessageState> = {}): QuickMessageState => ({
	host: "host-1",
	rev: nextRev(),
	recipients: [lead, fixer],
	chosen: lead.id,
	draft: { body: "", files: [], sending: false },
	applied: { from: quickBoxRun(), seq: 0 },
	...more,
});

/** What the box watches to size the window, and a way to say it changed. */
const watched: { node: Element; report(): void }[] = [];
class WatchedSize {
	constructor(private readonly changed: () => void) {}
	observe(node: Element) {
		watched.push({ node, report: () => this.changed() });
	}
	unobserve() {}
	disconnect() {}
}

let visibility: DocumentVisibilityState = "visible";
async function becomes(next: DocumentVisibilityState) {
	visibility = next;
	await act(async () => {
		document.dispatchEvent(new Event("visibilitychange"));
	});
	await settleQuickWindow();
}

async function show(first?: QuickMessageState) {
	render(<QuickMessageRoot />);
	await settleQuickWindow();
	if (first) await answerQuickWindow({ ...first, applied: { ...first.applied, from: quickBoxRun() } });
}

const field = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "lead" })) as HTMLTextAreaElement;
const kinds = () => quickWindow.told.map((intent) => intent.kind);
/** The showing each "opened" of the box was said for. */
const openings = () => quickWindow.told.flatMap((intent) => (intent.kind === "opened" ? [intent.opening] : []));
const wait = async (ms: number) => {
	await act(async () => {
		vi.advanceTimersByTime(ms);
	});
	await settleQuickWindow();
};

beforeEach(() => {
	rev = 0;
	language.value = "en";
	watched.length = 0;
	visibility = "visible";
	vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
	vi.stubGlobal("ResizeObserver", WatchedSize);
	quickWindow.reset();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.unstubAllGlobals();
	vi.restoreAllMocks();
});

describe("the quick message box's window (#3098)", () => {
	it("follows the box's height and keeps what was typed when a language loads and draws it again", async () => {
		await show(state());
		fireEvent.change(field(), { target: { value: "Typed before" } });
		act(() => {
			language.value = "ko";
			for (const changed of language.changed) changed();
		});
		const [size] = watched;
		expect(size?.node.isConnected).toBe(true);
		vi.spyOn(size?.node as Element, "getBoundingClientRect").mockReturnValue({ height: 120.4 } as DOMRect);
		act(() => size?.report());
		expect(quickWindow.resize).toHaveBeenCalledWith(121);
		// A state that answers none of what was typed since leaves it.
		await answerQuickWindow(state());
		expect(field()).toHaveProperty("value", "Typed before");
	});

	it("holds no Send for a file any more once a language draws the box again: hidden after, it says it closed", async () => {
		await show(state());
		fireEvent.change(field(), { target: { value: "See this" } });
		// A file whose reading does not end.
		const arrayBuffer = () => new Promise<ArrayBuffer>(() => {});
		const slow = { name: "notes.txt", type: "text/plain", size: 3, arrayBuffer };
		fireEvent.paste(field(), { clipboardData: webkitClipboard({ files: [slow] }) });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		act(() => {
			language.value = "ko";
			for (const changed of language.changed) changed();
		});
		await becomes("hidden");
		expect(lastQuickKind()).toBe("closed");
		expect(quickAsks().map((ask) => ask.kind)).not.toContain("send");
	});

	it("asks for the box's whole height, again only when the box changes, and scrolls in a window cut shorter", async () => {
		await show(state());
		const [size] = watched;
		const node = size?.node as Element;
		// The box at its whole height, in the page that scrolls when the window is shorter.
		const page = node.parentElement as HTMLElement;
		expect(page.dataset.slot).toBe("quick-message-frame");
		expect(page.className).toMatch(/\bh-full\b.*\boverflow-y-auto\b/);
		const box = vi.spyOn(node, "getBoundingClientRect").mockReturnValue({ height: 700 } as DOMRect);
		act(() => size?.report());
		// The display had room for less: the window stays shorter, the box as it was.
		act(() => size?.report());
		expect(quickWindow.resize.mock.calls).toEqual([[700]]);
		box.mockReturnValue({ height: 180 } as DOMRect);
		act(() => size?.report());
		expect(quickWindow.resize.mock.calls).toEqual([[700], [180]]);
	});

	it("shows none of a state older than one it showed", async () => {
		await show(state({ rev: 1 }));
		await answerQuickWindow(state({ rev: 3, draft: { body: "Ship it", files: [], sending: false, notice: { reason: "denied" } } }));
		await answerQuickWindow(state({ rev: 2, draft: { body: "Ship it", files: [], sending: true } }));
		expect(field()).toHaveProperty("readOnly", false);
		expect(screen.getByRole("alert")).toBeTruthy();
	});

	it("keeps its words when the main window started again, and gives them to the new one", async () => {
		await show(state({ rev: 4 }));
		fireEvent.change(field(), { target: { value: "Unsaid" } });
		await answerQuickWindow({ ...state(), host: "host-2", rev: 1, chosen: null, draft: null, applied: { from: "", seq: 0 } });
		expect(field()).toHaveProperty("value", "Unsaid");
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "choose", seq: 2, id: lead.id },
			{ kind: "write", seq: 3, to: lead.id, body: "Unsaid" },
		]);
		// Asked on the new one's state, which showed that it is new: not on
		// the number of the last state the old one sent.
		expect(quickAskedOn()).toEqual(["host-2:1", "host-2:1"]);
	});

	it("takes keys at once as it comes up, with nothing dimmed, and tells the main window none of them until it answered this showing: the draft being what the box showed, the words go then, once", async () => {
		vi.useFakeTimers();
		await show(state({ draft: { body: "old words", files: [], sending: false } }));
		await becomes("hidden");
		await becomes("visible");
		// What it showed when it was hidden, the person's to type on at once.
		expect(field()).toHaveProperty("value", "old words");
		expect(field()).toHaveProperty("readOnly", false);
		expect(buttonDisabled(screen.getByRole("button", { name: t("agents.chat.send") }))).toBe(false);
		expect(buttonDisabled(screen.getByRole("button", { name: t("team.composer.attach") }))).toBe(false);
		fireEvent.change(field(), { target: { value: "old words, and" } });
		fireEvent.change(field(), { target: { value: "old words, and more" } });
		expect(field()).toHaveProperty("value", "old words, and more");
		// Not after the pause typing is told by, nor as the box asks again.
		await wait(1_500);
		expect(quickAsks()).toEqual([]);
		expect(kinds().slice(-2)).toEqual(["opened", "opened"]);
		await answerQuickWindow(state({ rev: 7, draft: { body: "old words", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "old words, and more");
		expect(quickAsks()).toEqual([{ kind: "write", seq: 3, to: lead.id, body: "old words, and more" }]);
		// Typed on the answer, not on what the last showing left.
		expect(quickAskedOn()).toEqual([7]);
		await wait(1_500);
		expect(quickAsks()).toHaveLength(1);
		// What is typed from here goes as ever.
		fireEvent.change(field(), { target: { value: "old words, and more." } });
		await wait(150);
		expect(quickAsks()).toHaveLength(2);
	});

	it("drops what was typed as it came up, and its Enter, where the draft was changed in the main window while the box was hidden: it shows that draft, and nothing typed on the old words is told", async () => {
		vi.useFakeTimers();
		await show(state({ draft: { body: "old words", files: [], sending: false } }));
		await becomes("hidden");
		await becomes("visible");
		fireEvent.change(field(), { target: { value: "old words!" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await wait(1_500);
		expect(quickAsks()).toEqual([]);
		await answerQuickWindow(state({ draft: { body: "new words", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "new words");
		expect(field()).toHaveProperty("readOnly", false);
		await wait(1_500);
		expect(quickAsks()).toEqual([]);
		// What the person does on that draft is theirs.
		fireEvent.change(field(), { target: { value: "new words!" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toMatchObject([{ kind: "send", to: lead.id, body: "new words!" }]);
	});

	it("holds an Enter pressed as it came up, and sends once, with the words, when the main window's answer shows what the box showed", async () => {
		vi.useFakeTimers();
		await show(state());
		await becomes("hidden");
		await becomes("visible");
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		// On its way as far as the person sees; told to nobody yet.
		expect(field()).toHaveProperty("readOnly", true);
		expect(quickAsks()).toEqual([]);
		await answerQuickWindow(state({ rev: 5 }));
		expect(quickAsks()).toEqual([{ kind: "send", seq: 3, to: lead.id, body: "Ship it" }]);
		expect(quickAskedOn()).toEqual([5]);
		// Neither a later state nor a pause sends it again.
		await answerQuickWindow(state({ rev: 6 }));
		await wait(1_500);
		expect(quickAsks()).toHaveLength(1);
	});

	it("still sends an Enter pressed as it came up when the person hides the box before the main window answered: hidden, it hears and asks on until that Send is over, and says only then that it closed", async () => {
		vi.useFakeTimers();
		await show(state());
		await becomes("hidden");
		await becomes("visible");
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		// Hidden at once, as by the key that summons it.
		const before = kinds().length;
		await becomes("hidden");
		await wait(1_000);
		expect(new Set(kinds().slice(before))).toEqual(new Set(["opened"]));
		await answerQuickWindow(state({ rev: 5 }));
		expect(quickAsks()).toEqual([{ kind: "send", seq: 3, to: lead.id, body: "Ship it" }]);
		expect(quickAskedOn()).toEqual([5]);
		// Taken in hand by the main window, it is still on its way.
		const taken = { from: quickBoxRun(), seq: 3 };
		await answerQuickWindow(state({ rev: 6, draft: { body: "Ship it", files: [], sending: true }, applied: taken }));
		expect(lastQuickKind()).toBe("send");
		// With nothing left to ask for, it runs no clock while hidden.
		await wait(1_000);
		expect(vi.getTimerCount()).toBe(0);
		expect(lastQuickKind()).toBe("send");
		// It did not go: the words are the draft's, and the box closed.
		const refused = { body: "Ship it", files: [], sending: false, notice: { reason: "denied" as const } };
		await answerQuickWindow(state({ rev: 7, draft: refused, applied: taken }));
		expect(lastQuickKind()).toBe("closed");
		const said = kinds().length;
		await answerQuickWindow(state({ rev: 8, draft: { body: "Changed in Work", files: [], sending: false } }));
		await wait(3_000);
		expect(kinds()).toHaveLength(said);
		// Shown again and hidden with no Send on its way, it hears nothing more.
		await becomes("visible");
		await answerQuickWindow(state({ rev: 9, draft: refused }));
		expect(field()).toHaveProperty("value", "Ship it");
		await becomes("hidden");
		expect(lastQuickKind()).toBe("closed");
		const closed = kinds().length;
		await answerQuickWindow(state({ rev: 10, draft: { body: "Changed again", files: [], sending: false } }));
		expect(kinds()).toHaveLength(closed);
		await becomes("visible");
		expect(field()).toHaveProperty("value", "Ship it");
	});

	it("sends nothing for an Enter pressed as it came up, in a box hidden since, where the answer shows another draft: it closes then; nor where the person shows the box again first, the words still in it", async () => {
		vi.useFakeTimers();
		await show(state({ draft: { body: "old words", files: [], sending: false } }));
		await becomes("hidden");
		await becomes("visible");
		fireEvent.change(field(), { target: { value: "old words!" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await becomes("hidden");
		await answerQuickWindow(state({ draft: { body: "new words", files: [], sending: false } }));
		expect(quickAsks()).toEqual([]);
		expect(lastQuickKind()).toBe("closed");
		await becomes("visible");
		await answerQuickWindow(state({ draft: { body: "new words", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "new words");
		// Enter, hidden, and shown again before the main window answered.
		await becomes("hidden");
		await becomes("visible");
		fireEvent.change(field(), { target: { value: "new words!" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await becomes("hidden");
		await becomes("visible");
		expect(field()).toHaveProperty("value", "new words!");
		expect(field()).toHaveProperty("readOnly", false);
		await answerQuickWindow(state({ draft: { body: "new words", files: [], sending: false } }));
		await wait(1_500);
		// The words go, as typed on that draft; the Enter of the showing before does not.
		expect(quickAsks()).toMatchObject([{ kind: "write", to: lead.id, body: "new words!" }]);
	});

	it("keeps a notice closed as it came up until the main window answered: told then where the draft is what the box showed, and not where it changed", async () => {
		const refused = { body: "Ship it", files: [], sending: false, notice: { reason: "denied" } };
		const close = () => fireEvent.click(within(screen.getByRole("alert")).getByRole("button", { name: t("common.close") }));
		await show(state({ draft: refused }));
		await becomes("hidden");
		await becomes("visible");
		close();
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		await answerQuickWindow(state({ draft: refused }));
		expect(quickAsks()).toEqual([{ kind: "dismiss", to: lead.id }]);
		const changed = { ...refused, body: "Ship it, changed in Work" };
		await becomes("hidden");
		await becomes("visible");
		close();
		await answerQuickWindow(state({ draft: changed }));
		expect(quickAsks()).toHaveLength(1);
		// Nor does one closed in a showing that was never answered go in the next.
		await becomes("hidden");
		await becomes("visible");
		close();
		await becomes("hidden");
		await becomes("visible");
		await answerQuickWindow(state({ draft: changed }));
		expect(quickAsks()).toHaveLength(1);
	});

	it("comes up with an empty field after its words went, though it never heard so: the main window hides it once they are sent, and what is typed at once stands", async () => {
		await show(state());
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		// Taken in hand, then sent: the main window hides the box and says no more.
		await answerQuickWindow(
			state({ draft: { body: "Ship it", files: [], sending: true }, applied: { from: quickBoxRun(), seq: 2 } }),
		);
		await becomes("hidden");
		await becomes("visible");
		expect(field()).toHaveProperty("value", "");
		expect(field()).toHaveProperty("readOnly", false);
		fireEvent.change(field(), { target: { value: "Next" } });
		await answerQuickWindow(state());
		expect(field()).toHaveProperty("value", "Next");
		expect(quickAsks().slice(-1)).toMatchObject([{ kind: "write", to: lead.id, body: "Next" }]);
		// Hidden mid-send by the person, and it did not go: the draft is shown.
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		await becomes("hidden");
		await becomes("visible");
		expect(field()).toHaveProperty("value", "");
		fireEvent.change(field(), { target: { value: "More" } });
		const told = quickAsks().length;
		await answerQuickWindow(state({ draft: { body: "Next", files: [], sending: false, notice: { reason: "denied" } } }));
		expect(field()).toHaveProperty("value", "Next");
		expect(quickAsks()).toHaveLength(told);
	});

	it("takes for a showing's answer only the state that names it: one still on its way from the showing before changes nothing, and what was typed waits for the right one", async () => {
		await show(state({ draft: { body: "old words", files: [], sending: false } }));
		const before = quickOpening();
		await becomes("hidden");
		await becomes("visible");
		fireEvent.change(field(), { target: { value: "old words, and more" } });
		// Sent before the box came up this time: another draft then.
		await answerQuickWindow(state({ opening: before, draft: { body: "as it was a while ago", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "old words, and more");
		expect(quickAsks()).toEqual([]);
		await answerQuickWindow(state({ draft: { body: "old words", files: [], sending: false } }));
		expect(quickAsks()).toMatchObject([{ kind: "write", to: lead.id, body: "old words, and more" }]);
	});

	it("shows this showing's draft also where the main window never answered the last words of the showing before", async () => {
		await show(state());
		fireEvent.change(field(), { target: { value: "Half a thought" } });
		await becomes("hidden");
		expect(quickAsks()).toEqual([{ kind: "write", seq: 1, to: lead.id, body: "Half a thought" }]);
		await becomes("visible");
		expect(field()).toHaveProperty("value", "Half a thought");
		// It answers the showing, and names no edit of the box.
		await answerQuickWindow(state({ draft: { body: "Written in Work since", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "Written in Work since");
		expect(field()).toHaveProperty("readOnly", false);
	});

	it("says, with what the person does, the state its words were taken from: not one it only heard while they typed", async () => {
		vi.useFakeTimers();
		await show(state({ rev: 4 }));
		fireEvent.change(field(), { target: { value: "Ship" } });
		// Heard while the words wait to go: another's change of the draft.
		await answerQuickWindow(state({ rev: 5, draft: { body: "From Work", files: [], sending: false } }));
		await wait(150);
		expect(quickAsks()).toEqual([{ kind: "write", seq: 1, to: lead.id, body: "Ship" }]);
		expect(quickAskedOn()).toEqual([4]);
		// Answered, the words are the main window's, and the next are typed on them.
		await answerQuickWindow(
			state({ rev: 6, draft: { body: "Ship", files: [], sending: false }, applied: { from: quickBoxRun(), seq: 1 } }),
		);
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAskedOn()).toEqual([4, 6]);
	});

	it("closes on a press in the room around the box, its words given to the main window first", async () => {
		await show(state());
		fireEvent.change(field(), { target: { value: "Half a thought" } });
		const room = document.querySelector<HTMLElement>('[data-slot="quick-message-room"]');
		expect(room?.className).toMatch(/\bpx-7\b/);
		// In the box, or another button in the room: it stays.
		fireEvent.pointerDown(field(), { button: 0 });
		fireEvent.pointerDown(room as HTMLElement, { button: 2 });
		expect(quickWindow.hide).not.toHaveBeenCalled();
		fireEvent.pointerDown(room as HTMLElement, { button: 0 });
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledTimes(1);
		expect(quickAsks()).toEqual([expect.objectContaining({ kind: "write", to: lead.id, body: "Half a thought" })]);
		expect(lastQuickKind()).toBe("closed");
	});

	it("has no room around the box where the desktop draws no see-through windows", async () => {
		window.history.replaceState(null, "", "?quickMessage=1&opaque=1");
		try {
			await show(state());
			const room = document.querySelector<HTMLElement>('[data-slot="quick-message-room"]');
			expect(room?.className).not.toMatch(/\bp[xtb]-\d/);
			// The window is the pane's surface to its edge.
			expect(room?.parentElement?.className).toMatch(/\bbg-glass-pane\b/);
			// With no shadow, for the card and the list, that the window's edge
			// would cut and that would show between them.
			expect(room?.parentElement?.className).toContain("[--glass-shadow-menu:0_0_transparent]");
		} finally {
			window.history.replaceState(null, "", "/");
		}
	});

	it("ties its missing shadow to the page's mark for a web view without the graphics card", async () => {
		await show(state());
		// The mark is `markMissingBackdropBlur`'s; without it the box has its
		// shadow.
		const frame =
			document.querySelector('[data-slot="quick-message-frame"]')?.className.split(" ") ?? [];
		expect(frame).toContain("in-data-[backdrop-blur=none]:[--glass-shadow-menu:0_0_transparent]");
		expect(frame).not.toContain("[--glass-shadow-menu:0_0_transparent]");
	});

	it("is shown when first drawn in a shown window, with no word from the native side", async () => {
		// Built at the press, the window was shown before the page listened for it.
		await show({ ...state(), chosen: null, draft: null });
		expect(kinds()).toEqual(["opened"]);
		const search = screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") });
		expect(document.activeElement).toBe(search);
		fireEvent.keyDown(search, { key: "Enter" });
		expect(document.activeElement).toBe(field());
	});

	it("counts one showing where the native side and the page both tell of it, in either order, and what is typed between the two stays; a second word from the native side is the box shown again", async () => {
		visibility = "hidden";
		await show();
		expect(kinds()).toEqual([]);
		// The page sees itself shown, then the native side says so.
		await becomes("visible");
		await answerQuickWindow(state());
		fireEvent.change(field(), { target: { value: "Typed between the two" } });
		await act(async () => quickWindow.shown?.());
		expect(openings()).toEqual([1, 1]);
		// Asked again what to show, it is told a draft without those words yet.
		await answerQuickWindow(state());
		expect(field()).toHaveProperty("value", "Typed between the two");
		// The native side first, then the page.
		await becomes("hidden");
		await act(async () => quickWindow.shown?.());
		await becomes("visible");
		expect(openings()).toEqual([1, 1, 2, 2]);
		// Shown by the native side again with no hide the page saw between:
		// what was typed until then goes first, as the showing's own.
		await answerQuickWindow(state());
		fireEvent.change(field(), { target: { value: "Typed before it is shown again" } });
		await act(async () => quickWindow.shown?.());
		await settleQuickWindow();
		expect(openings()).toEqual([1, 1, 2, 2, 3]);
		expect(kinds().slice(-2)).toEqual(["write", "opened"]);
		// Hidden, then told of by the one that had not spoken for the showing
		// before: a new showing all the same, not the second word of that one.
		await becomes("hidden");
		await becomes("visible");
		expect(openings().slice(-1)).toEqual([4]);
	});

	it("says nothing once hidden but that it closed, and says it opened when shown again", async () => {
		vi.useFakeTimers();
		// Nobody answers: no main window holds the box.
		await show();
		await wait(1_500);
		expect(kinds()).toEqual(["opened", "opened"]);
		await becomes("hidden");
		await wait(5_000);
		expect(kinds()).toEqual(["opened", "opened", "closed"]);
		await becomes("visible");
		expect(lastQuickKind()).toBe("opened");
	});

	it("asks the main window again, never sending twice, when a choice or a Send goes unanswered", async () => {
		vi.useFakeTimers();
		await show(state());
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.keyDown(screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") }), { key: "ArrowDown" });
		fireEvent.keyDown(screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") }), { key: "Enter" });
		await wait(3_500);
		expect(kinds()).toEqual(["opened", "choose", "opened"]);
		// The main window that answers is a new one; the box sends again only by the person.
		await answerQuickWindow({ ...state(), host: "host-2", rev: 1, chosen: lead.id, applied: { from: "", seq: 0 } });
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await wait(3_500);
		expect(kinds().filter((kind) => kind === "send")).toHaveLength(1);
		expect(lastQuickKind()).toBe("opened");
	});
});
