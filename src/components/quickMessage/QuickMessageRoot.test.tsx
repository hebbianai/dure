// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import {
	answerQuickWindow,
	lastQuickKind,
	quickAskedOn,
	quickAsks,
	quickBoxRun,
	quickWindow,
	settleQuickWindow,
} from "@/test/quickMessageWindowFake";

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

	it("takes no words and no Send on what the last showing left, until the main window answers this showing with the draft as it is now", async () => {
		await show(state({ draft: { body: "old box words", files: [], sending: false } }));
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") });
		expect(send()).toHaveProperty("disabled", false);
		await becomes("hidden");
		await becomes("visible");
		// What it showed when it was hidden, for the moment the answer takes.
		expect(field()).toHaveProperty("value", "old box words");
		expect(field()).toHaveProperty("readOnly", true);
		expect(send()).toHaveProperty("disabled", true);
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toHaveProperty("disabled", true);
		// Keys on their way to it are not typed onto the old words, and Enter
		// sends none of them.
		fireEvent.change(field(), { target: { value: "old box words!" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(field()).toHaveProperty("value", "old box words");
		// The draft was changed in the main window while the box was hidden.
		await answerQuickWindow(state({ draft: { body: "new words", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "new words");
		expect(field()).toHaveProperty("readOnly", false);
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toHaveProperty("disabled", false);
		fireEvent.change(field(), { target: { value: "new words!" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "send", seq: 2, to: lead.id, body: "new words!" }]);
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

	it("is shown when first drawn in a shown window, with no word from the native side", async () => {
		// Built at the press, the window was shown before the page listened for it.
		await show({ ...state(), chosen: null, draft: null });
		expect(kinds()).toEqual(["opened"]);
		const search = screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") });
		expect(document.activeElement).toBe(search);
		fireEvent.keyDown(search, { key: "Enter" });
		expect(document.activeElement).toBe(field());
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
