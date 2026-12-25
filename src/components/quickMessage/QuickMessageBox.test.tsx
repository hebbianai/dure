// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CHAT_COMPOSER_REASON_SHOW_MS } from "@/components/agents/chat/ChatComposerShell";
import { t } from "@/lib/i18n";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import {
	answerQuickWindow,
	lastQuickKind,
	quickAsks,
	quickBoxRun,
	quickWindow,
	settleQuickWindow,
} from "@/test/quickMessageWindowFake";

vi.mock("@/lib/ipc/quickMessage", async () => (await import("@/test/quickMessageWindowFake")).fakeQuickMessageIpc);
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setTitle: async () => {} }) }));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<object>()),
	startWebviewKeyboardFocus: () => () => {},
}));
vi.mock("@/lib/quickMessage/quickMessageSettings", () => ({ readSavedSettings: async () => {} }));

import { QuickMessageRoot } from "@/components/quickMessage/QuickMessageRoot";

const lead: QuickRecipient = { id: "local\nlead", name: "lead", waits: true, kind: "message", files: true };
const near: QuickRecipient = { id: "local\nfixer", name: "fixer", detail: "This computer", waits: false, kind: "message", files: true };
const far: QuickRecipient = { id: "studio\nfixer", name: "fixer", detail: "studio-2", waits: true, kind: "message", files: true };
const docs: QuickRecipient = { id: "local\ndocs", name: "docs", waits: false, kind: "opensInDure", files: false };

let rev = 0;
const nextRev = () => {
	rev += 1;
	return rev;
};
const state = (more: Partial<QuickMessageState> = {}): QuickMessageState => ({
	host: "host-1",
	rev: nextRev(),
	recipients: [lead, near, far, docs],
	chosen: lead.id,
	draft: { body: "", files: [], sending: false },
	applied: { from: quickBoxRun(), seq: 0 },
	...more,
});
const draft = (more: Partial<NonNullable<QuickMessageState["draft"]>>) => ({
	body: "",
	files: [],
	sending: false,
	...more,
});

async function show(first: QuickMessageState = state()) {
	render(<QuickMessageRoot />);
	await settleQuickWindow();
	await answerQuickWindow({ ...first, applied: { ...first.applied, from: first.applied.from || quickBoxRun() } });
}

const field = (name = "lead") =>
	screen.getByPlaceholderText(t("team.composer.placeholder", { name })) as HTMLTextAreaElement;
const search = () => screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") });
const options = () => screen.getAllByRole("option").map((each) => each.textContent);
const toButton = () => document.querySelector('button[aria-haspopup="listbox"]') as HTMLButtonElement;
const file = (id: string, fileName: string) => ({ id, fileName, mediaType: "text/plain", bytes: 4 });

beforeEach(() => {
	rev = 0;
	quickWindow.reset();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("the quick message box (#3098)", () => {
	it("shows whom it writes to and their draft, and sends the words typed on Enter", async () => {
		await show(state({ draft: draft({ body: "From Work" }) }));
		expect(field()).toHaveProperty("value", "From Work");
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "send", seq: 2, to: lead.id, body: "Ship it" }]);
	});

	it("sends what is typed after a pause, numbered in order", async () => {
		vi.useFakeTimers();
		await show();
		fireEvent.change(field(), { target: { value: "Sh" } });
		fireEvent.change(field(), { target: { value: "Ship" } });
		act(() => vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "write", seq: 2, to: lead.id, body: "Ship" }]);
	});

	it("puts a key that lands before the box drew the main window's words at the end of those words, and writes back none of the words they replaced", async () => {
		vi.useFakeTimers();
		await show(state({ draft: draft({ body: "Ship" }) }));
		fireEvent.change(field(), { target: { value: "Ship it" } });
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "write", seq: 1, to: lead.id, body: "Ship it" }]);
		// The main window's words hold another's by now. The next key reaches
		// the field before the box has drawn them.
		const theirs = state({ draft: draft({ body: "Kept\nShip it" }), applied: { from: quickBoxRun(), seq: 1 } });
		act(() => {
			quickWindow.heard?.(theirs);
			fireEvent.change(field(), { target: { value: "Ship it!" } });
		});
		expect(field()).toHaveProperty("value", "Kept\nShip it!");
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks().slice(1)).toEqual([{ kind: "write", seq: 2, to: lead.id, body: "Kept\nShip it!" }]);
		// A key typed inside the words that were replaced has no place in the
		// new ones: the field is drawn as they are, and nothing is written.
		const more = state({ draft: draft({ body: "Kept\nShip it! Now" }), applied: { from: quickBoxRun(), seq: 2 } });
		act(() => {
			quickWindow.heard?.(more);
			fireEvent.change(field(), { target: { value: "Kept\nShip that!" } });
		});
		expect(field()).toHaveProperty("value", "Kept\nShip it! Now");
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks()).toHaveLength(2);
		// The next key is typed on what the field shows, and written as it is.
		fireEvent.change(field(), { target: { value: "Kept\nShip it! Now." } });
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks().slice(2)).toEqual([{ kind: "write", seq: 3, to: lead.id, body: "Kept\nShip it! Now." }]);
	});

	it("sends nothing for an Enter that lands before the box drew the words it just took: the person has not seen them", async () => {
		vi.useFakeTimers();
		await show(state({ draft: draft({ body: "" }) }));
		fireEvent.change(field(), { target: { value: "one" } });
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "write", seq: 1, to: lead.id, body: "one" }]);
		const theirs = state({ draft: draft({ body: "Kept\none" }), applied: { from: quickBoxRun(), seq: 1 } });
		act(() => {
			quickWindow.heard?.(theirs);
			fireEvent.keyDown(field(), { key: "Enter" });
		});
		await settleQuickWindow();
		expect(field()).toHaveProperty("value", "Kept\none");
		expect(quickAsks()).toHaveLength(1);
		// Drawn, the same Enter sends them.
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks().slice(1)).toEqual([{ kind: "send", seq: 2, to: lead.id, body: "Kept\none" }]);
	});

	it("sends the words of a person who types without a pause as they go, never waiting for the keys to stop", async () => {
		vi.useFakeTimers();
		await show();
		// A key each 60 ms: the words go 100 ms after the first that has not
		// gone, whatever is typed meanwhile.
		fireEvent.change(field(), { target: { value: "S" } });
		act(() => void vi.advanceTimersByTime(60));
		fireEvent.change(field(), { target: { value: "Sh" } });
		act(() => void vi.advanceTimersByTime(60));
		fireEvent.change(field(), { target: { value: "Shi" } });
		act(() => void vi.advanceTimersByTime(60));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "write", seq: 2, to: lead.id, body: "Sh" }]);
		fireEvent.change(field(), { target: { value: "Ship" } });
		act(() => void vi.advanceTimersByTime(60));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "write", seq: 2, to: lead.id, body: "Sh" },
			{ kind: "write", seq: 4, to: lead.id, body: "Ship" },
		]);
		// Nothing more goes once all of it went.
		act(() => void vi.advanceTimersByTime(1_000));
		await settleQuickWindow();
		expect(quickAsks()).toHaveLength(2);
	});

	it("is read-only while its words are on their way, and says why a post was refused", async () => {
		await show(state({ draft: draft({ body: "Ship it", sending: true }) }));
		expect(field()).toHaveProperty("readOnly", true);
		await answerQuickWindow(state({ draft: draft({ body: "Ship it", notice: { reason: "denied" } }) }));
		expect(field()).toHaveProperty("readOnly", false);
		fireEvent.click(within(screen.getByRole("alert")).getByRole("button", { name: t("common.close") }));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "dismiss", to: lead.id }]);
	});

	it("says that its words are on their way once that has lasted, from Enter on, and nothing for a send that ended sooner", async () => {
		vi.useFakeTimers();
		await show();
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		expect(screen.queryByRole("status")).toBeNull();
		await answerQuickWindow(state({ draft: draft({ body: "Ship it", sending: true }), applied: { from: quickBoxRun(), seq: 2 } }));
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
		expect(screen.queryByRole("status")).toBeNull();
		act(() => void vi.advanceTimersByTime(1));
		const line = screen.getByRole("status");
		expect(line.textContent).toBe(t("agents.nativeChat.reason.sending"));
		expect(field().getAttribute("aria-describedby")).toBe(line.id);
		// Sent: the line goes with the words.
		await answerQuickWindow(state({ applied: { from: quickBoxRun(), seq: 2 } }));
		expect(screen.queryByRole("status")).toBeNull();
		expect(field().getAttribute("aria-describedby")).toBeNull();
		// A send that ended sooner showed none.
		fireEvent.change(field(), { target: { value: "And tag it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
		await answerQuickWindow(state({ applied: { from: quickBoxRun(), seq: 4 } }));
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS));
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("closes the list on Esc first, then hides the box, saying last that it closed", async () => {
		await show();
		fireEvent.click(toButton());
		fireEvent.keyDown(search(), { key: "Escape" });
		expect(screen.queryByRole("listbox")).toBeNull();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		fireEvent.keyDown(field(), { key: "Escape" });
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledOnce();
		expect(lastQuickKind()).toBe("closed");
	});

	it("finds an agent by name, and picks it with the arrows and Enter", async () => {
		await show();
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		expect(options()).toEqual([
			t("app.menuBar.rowDetail", { name: "fixer", detail: "This computer" }),
			t("app.menuBar.rowDetail", { name: "fixer", detail: "studio-2" }),
			t("app.quickMessage.newAgent"),
		]);
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		// Until the main window has it, nothing of another's is shown.
		expect(field("fixer")).toHaveProperty("value", "");
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: far.id }]);
	});

	it("takes keys at once for the one just chosen, tells none of them and sends nothing until the main window said what that one's draft holds, then writes them after it", async () => {
		vi.useFakeTimers();
		await show(state({ draft: draft({ body: "For the lead" }) }));
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		// A main window that is slow to answer loses the person no key.
		expect(field("fixer")).toHaveProperty("readOnly", false);
		fireEvent.change(field("fixer"), { target: { value: "He" } });
		fireEvent.change(field("fixer"), { target: { value: "Hello" } });
		expect(field("fixer")).toHaveProperty("value", "Hello");
		// The box does not know the draft these words would be written over.
		expect(send().disabled).toBe(true);
		fireEvent.keyDown(field("fixer"), { key: "Enter" });
		act(() => void vi.advanceTimersByTime(1_000));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: far.id }]);
		expect(field("fixer")).toHaveProperty("value", "Hello");
		// A state from before the choice was applied changes nothing of that.
		await answerQuickWindow(state({ draft: draft({ body: "For the lead" }) }));
		expect(field("fixer")).toHaveProperty("value", "Hello");
		// The answer: that one's own draft stays, and the words follow it.
		await answerQuickWindow(
			state({ chosen: far.id, draft: draft({ body: "Fixer's own" }), applied: { from: quickBoxRun(), seq: 1 } }),
		);
		expect(field("fixer")).toHaveProperty("value", "Fixer's own\nHello");
		expect(send().disabled).toBe(false);
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "choose", seq: 1, id: far.id },
			{ kind: "write", seq: 2, to: far.id, body: "Fixer's own\nHello" },
		]);
		// From then on the words go as typed, and Enter sends them.
		fireEvent.change(field("fixer"), { target: { value: "Fixer's own\nHello there" } });
		fireEvent.keyDown(field("fixer"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks().slice(2)).toEqual([{ kind: "send", seq: 4, to: far.id, body: "Fixer's own\nHello there" }]);
	});

	it("takes along the words typed for the one just chosen where the person turns from that one before the main window answered, by another choice and by Esc alike: they go after whatever that one's draft holds", async () => {
		await show(state({ draft: draft({ body: "For the lead" }) }));
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		fireEvent.change(field("fixer"), { target: { value: "Hello" } });
		// Another is chosen: the words stay the fixer's, whose draft the box
		// never saw, and the field is the new one's.
		fireEvent.keyDown(field("fixer"), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "lead" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "choose", seq: 1, id: far.id },
			{ kind: "write", seq: 2, to: far.id, body: "Hello", after: true },
			{ kind: "choose", seq: 3, id: lead.id },
		]);
		expect(field()).toHaveProperty("value", "");
		// Esc before the main window answered that choice either: the words go
		// first, and the box says last that it closed.
		fireEvent.change(field(), { target: { value: "Hi" } });
		fireEvent.keyDown(field(), { key: "Escape" });
		await settleQuickWindow();
		expect(quickAsks().slice(3)).toEqual([{ kind: "write", seq: 4, to: lead.id, body: "Hi", after: true }]);
		expect(quickWindow.hide).toHaveBeenCalledOnce();
		expect(lastQuickKind()).toBe("closed");
		// Shown again, the box shows the draft that took them, and tells them
		// to nobody again.
		await act(async () => quickWindow.shown?.());
		await answerQuickWindow(state({ draft: draft({ body: "For the lead\nHi" }), applied: { from: quickBoxRun(), seq: 4 } }));
		expect(field()).toHaveProperty("value", "For the lead\nHi");
		await settleQuickWindow();
		expect(quickAsks()).toHaveLength(4);
	});

	it("takes those words along as well where the box is shown again with no word that it hid, and puts what is typed next after the draft that took them", async () => {
		await show(state({ draft: draft({ body: "For the lead" }) }));
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		fireEvent.change(field("fixer"), { target: { value: "Hello" } });
		// The native side says a second time that the box is shown: a new
		// showing, which the page saw no hide before.
		await act(async () => quickWindow.shown?.());
		await act(async () => quickWindow.shown?.());
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "choose", seq: 1, id: far.id },
			{ kind: "write", seq: 2, to: far.id, body: "Hello", after: true },
		]);
		expect(field("fixer")).toHaveProperty("value", "");
		// Typed on before the main window answered this showing: Send is off
		// until the box shows what that draft holds.
		fireEvent.change(field("fixer"), { target: { value: "there" } });
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		expect(send().disabled).toBe(true);
		fireEvent.keyDown(field("fixer"), { key: "Enter" });
		await answerQuickWindow(
			state({ chosen: far.id, draft: draft({ body: "Fixer's own\nHello" }), applied: { from: quickBoxRun(), seq: 2 } }),
		);
		expect(field("fixer")).toHaveProperty("value", "Fixer's own\nHello\nthere");
		expect(send().disabled).toBe(false);
		await settleQuickWindow();
		expect(quickAsks().slice(2)).toEqual([{ kind: "write", seq: 4, to: far.id, body: "Fixer's own\nHello\nthere" }]);
	});

	it("takes along what was typed in a box shown again for one just chosen where another is chosen before the main window answered", async () => {
		await show(state({ draft: draft({ body: "For the lead" }) }));
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		// Hidden and shown again before the main window answered the choice.
		await act(async () => quickWindow.shown?.());
		await act(async () => quickWindow.shown?.());
		fireEvent.change(field("fixer"), { target: { value: "there" } });
		fireEvent.keyDown(field("fixer"), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "lead" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "choose", seq: 1, id: far.id },
			{ kind: "write", seq: 3, to: far.id, body: "there", after: true },
			{ kind: "choose", seq: 4, id: lead.id },
		]);
		expect(field()).toHaveProperty("value", "");
	});

	it("tells nobody of words typed and taken away again while a choice waits, and shows the chosen one's draft once the main window answers", async () => {
		await show(state({ draft: draft({ body: "For the lead" }) }));
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		fireEvent.change(field("fixer"), { target: { value: "H" } });
		fireEvent.change(field("fixer"), { target: { value: "" } });
		await answerQuickWindow(
			state({ chosen: far.id, draft: draft({ body: "Fixer's own" }), applied: { from: quickBoxRun(), seq: 1 } }),
		);
		expect(field("fixer")).toHaveProperty("value", "Fixer's own");
		const send = screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		expect(send.disabled).toBe(false);
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: far.id }]);
	});

	it("brings the row the arrows reach into view, the last ones too, for a window too short for the list", async () => {
		const scrolled: (string | null)[] = [];
		Element.prototype.scrollIntoView = function (this: Element) {
			scrolled.push(this.textContent);
		};
		try {
			await show();
			fireEvent.click(toButton());
			fireEvent.keyDown(search(), { key: "ArrowUp" });
			expect(scrolled[scrolled.length - 1]).toBe(t("app.quickMessage.newAgent"));
			fireEvent.keyDown(search(), { key: "ArrowUp" });
			expect(scrolled[scrolled.length - 1]).toContain("docs");
		} finally {
			Reflect.deleteProperty(Element.prototype, "scrollIntoView");
		}
	});

	it("says when no agent has that name", async () => {
		await show();
		fireEvent.click(toButton());
		fireEvent.change(search(), { target: { value: "nobody" } });
		expect(screen.getByText(t("app.quickMessage.noMatch"))).toBeTruthy();
		expect(options()).toEqual([t("app.quickMessage.newAgent")]);
	});

	it("opens in Dure an agent only Work writes to, and never chooses it", async () => {
		await show();
		fireEvent.click(toButton());
		const greyed = screen.getAllByRole("option").find((each) => each.textContent?.includes("docs"));
		expect(greyed?.getAttribute("aria-disabled")).toBe("true");
		expect(greyed?.textContent).toContain(t("app.quickMessage.opensInDure"));
		fireEvent.click(greyed as HTMLElement);
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "openInDure", id: docs.id }]);
	});

	it("lists whom to write to while nobody is chosen, and offers only New agent with no agents", async () => {
		await show(state({ recipients: [], chosen: null, draft: null }));
		expect(options()).toEqual([t("app.quickMessage.newAgent")]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "newAgent" }]);
	});

	it("asks for a choice on the To button while nobody is chosen, in words apart from the search field's", async () => {
		await show(state({ chosen: null, draft: null }));
		expect(toButton().textContent).toBe(t("app.quickMessage.chooseAgent"));
		expect(search().getAttribute("placeholder")).toBe(t("app.quickMessage.findAgent"));
		expect(t("app.quickMessage.chooseAgent")).not.toBe(t("app.quickMessage.findAgent"));
	});

	it("shows the files the main window holds and takes one away by its id", async () => {
		await show(state({ draft: draft({ files: [file("file-1", "a.txt"), file("file-2", "b.txt")] }) }));
		const [first] = screen.getAllByRole("button", { name: t("agents.chat.attachmentRemove") });
		fireEvent.click(first as HTMLElement);
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "detach", to: lead.id, id: "file-1" }]);
	});

	it("shows the message the draft answers, with the way to let it go", async () => {
		await show(state({ draft: draft({ body: "Yes", quote: { is: "words", name: "lead", words: "Shall I ship?" } }) }));
		expect(screen.getByText(t("team.message.quote", { name: "lead", words: "Shall I ship?" }))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.replyDrop") }));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "unquote", to: lead.id }]);
	});

	it("offers nobody else while its words are on their way", async () => {
		await show();
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		// Sent, not answered yet.
		expect(toButton()).toHaveProperty("disabled", true);
		fireEvent.keyDown(field(), { key: "Tab" });
		expect(screen.queryByRole("listbox")).toBeNull();
		await answerQuickWindow(state({ draft: draft({ body: "Ship it", sending: true }), applied: { from: quickBoxRun(), seq: 2 } }));
		expect(toButton()).toHaveProperty("disabled", true);
		fireEvent.click(toButton());
		expect(screen.queryByRole("listbox")).toBeNull();
	});

	it("keeps a reply and files as they were shown while they go", async () => {
		await show(
			state({
				draft: draft({
					body: "Yes",
					files: [file("file-1", "a.txt")],
					sending: true,
					quote: { is: "words", name: "lead", words: "Shall I ship?" },
				}),
			}),
		);
		expect(screen.queryByRole("button", { name: t("team.composer.replyDrop") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") })).toBeNull();
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toHaveProperty("disabled", true);
	});

	it("shows a file it adds at once, and sends it from an empty field once it is read", async () => {
		await show();
		let finish: (bytes: ArrayBuffer) => void = () => {};
		const picked = {
			name: "notes.txt",
			type: "text/plain",
			size: 2,
			arrayBuffer: () =>
				new Promise<ArrayBuffer>((resolve) => {
					finish = resolve;
				}),
		};
		await act(async () => {
			fireEvent.drop(field(), { dataTransfer: { types: ["Files"], files: [picked] } });
		});
		// Held back while the file is read.
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		await act(async () => finish(new Uint8Array([1, 2]).buffer));
		await settleQuickWindow();
		expect(screen.getByText("notes.txt")).toBeTruthy();
		const [attach, send] = quickAsks();
		expect(attach).toMatchObject({
			kind: "attach",
			to: lead.id,
			files: [{ fileName: "notes.txt", mediaType: "text/plain", bytes: 2, dataB64: "AQI=" }],
		});
		expect(send).toMatchObject({ kind: "send", to: lead.id, body: "" });
		// The main window's file is the same one, by the box's id for it.
		const id = attach?.kind === "attach" ? (attach.files[0]?.id ?? "") : "";
		const seq = send?.kind === "send" ? send.seq : 0;
		await answerQuickWindow(
			state({ draft: draft({ files: [file(id, "notes.txt")], sending: true }), applied: { from: quickBoxRun(), seq } }),
		);
		expect(screen.getAllByText("notes.txt")).toHaveLength(1);
	});

	it("gives its field the keys again once its file picker closes, with files or with none", async () => {
		await show();
		const attach = screen.getByRole("button", { name: t("team.composer.attach") });
		const picker = document.querySelector('input[type="file"]') as HTMLInputElement;
		const closes = [
			() => fireEvent(picker, new Event("cancel")),
			() => fireEvent.change(picker, { target: { files: [] } }),
		];
		for (const close of closes) {
			// The press that opens the picker leaves the keys on the paperclip.
			act(() => attach.focus());
			fireEvent.click(attach);
			expect(document.activeElement).toBe(attach);
			close();
			expect(document.activeElement).toBe(field());
		}
	});

	it("leaves the Enter and Esc that end an input method's composition to it", async () => {
		await show();
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "Enter", keyCode: 229 });
		fireEvent.keyDown(search(), { key: "Escape", keyCode: 229 });
		expect(screen.getByRole("listbox")).toBeTruthy();
		fireEvent.keyDown(search(), { key: "Escape" });
		fireEvent.change(field(), { target: { value: "Hello" } });
		fireEvent.keyDown(field(), { key: "Enter", keyCode: 229 });
		fireEvent.keyDown(field(), { key: "Escape", keyCode: 229 });
		await settleQuickWindow();
		expect(quickWindow.hide).not.toHaveBeenCalled();
		expect(quickAsks().filter((ask) => ask.kind !== "write")).toEqual([]);
	});

	it("says in the composer's own words why an agent takes no prompt now, with Send off and the words kept, until it does", async () => {
		const codex: QuickRecipient = { id: "local\ncodex", name: "codex", waits: false, kind: "prompt", files: true };
		const working = t("agents.nativeChat.reason.working");
		const shown = (held?: string) =>
			state({ recipients: [lead, codex], chosen: codex.id, draft: draft({ body: "Next, the tests", ...(held === undefined ? {} : { held }) }) });
		await show(shown(working));
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		const reason = screen.getByRole("status");
		expect(reason.textContent).toBe(working);
		expect(field("codex").getAttribute("aria-describedby")).toBe(reason.id);
		expect(send().disabled).toBe(true);
		// The words stay to be changed, and Enter sends none of them.
		expect(field("codex")).toHaveProperty("readOnly", false);
		fireEvent.keyDown(field("codex"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(field("codex")).toHaveProperty("value", "Next, the tests");
		// Send off without words: the composer has not said yet, or says it
		// elsewhere.
		await answerQuickWindow(shown(""));
		expect(screen.queryByRole("status")).toBeNull();
		expect(send().disabled).toBe(true);
		// It takes a prompt again: Send is back by itself.
		await answerQuickWindow(shown());
		expect(send().disabled).toBe(false);
		fireEvent.keyDown(field("codex"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "send", seq: 1, to: codex.id, body: "Next, the tests" }]);
	});

	it("sends at once, by Enter, words typed in place of ones the composer held Send for, and none where it holds Send whatever the words", async () => {
		vi.useFakeTimers();
		const chatty: QuickRecipient = { id: "local\nchatty", name: "chatty", waits: false, kind: "prompt", files: true };
		const shown = (more: Partial<NonNullable<QuickMessageState["draft"]>> = {}) =>
			state({ recipients: [lead, chatty], chosen: chatty.id, draft: draft(more) });
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		// One of Dure's own commands: Send is off for those words.
		const command = { body: "/clear", held: "", heldForWords: "/clear", inDure: t("app.quickMessage.commandInDure", { command: "/clear" }) };
		await show(shown(command));
		expect(send().disabled).toBe(true);
		fireEvent.keyDown(field("chatty"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		// Other words, and Enter before the main window heard of them: they go
		// to the composer with the Send, which answers for them.
		fireEvent.change(field("chatty"), { target: { value: "Ship it" } });
		// The button says the same as Enter does.
		expect(send().disabled).toBe(false);
		fireEvent.change(field("chatty"), { target: { value: "/clear" } });
		expect(send().disabled).toBe(true);
		fireEvent.change(field("chatty"), { target: { value: "Ship it" } });
		fireEvent.keyDown(field("chatty"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "send", seq: 4, to: chatty.id, body: "Ship it" }]);
		// The words went with the Send: none go again after it.
		act(() => void vi.advanceTimersByTime(1_000));
		await settleQuickWindow();
		expect(quickAsks()).toHaveLength(1);

		// A hold that is not of the words (its load failed): changed words
		// are written, and Enter sends none of them.
		await answerQuickWindow({
			...shown({ body: "Ship it", held: "", inDure: t("agents.chat.loadFailed") }),
			applied: { from: quickBoxRun(), seq: 4 },
		});
		fireEvent.change(field("chatty"), { target: { value: "Ship it now" } });
		fireEvent.keyDown(field("chatty"), { key: "Enter" });
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks().slice(1)).toEqual([{ kind: "write", seq: 5, to: chatty.id, body: "Ship it now" }]);
	});

	it("says in its one line what only Dure can do for the agent, beside a button that opens Dure on it, with Send on or off as the composer says", async () => {
		const chatty: QuickRecipient = { id: "local\nchatty", name: "chatty", waits: true, kind: "prompt", files: true };
		const shown = (more: Partial<NonNullable<QuickMessageState["draft"]>> = {}) =>
			state({ recipients: [lead, chatty], chosen: chatty.id, draft: draft({ body: "Ship it", ...more }) });
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		const open = () => screen.queryByRole("button", { name: t("app.menuBar.open") }) as HTMLButtonElement | null;
		// It waits for an approval: Send stays on, beside what it waits for.
		const waits = t("agents.chat.permissionRequired");
		await show(shown({ inDure: waits }));
		const line = screen.getByRole("status");
		expect(line.textContent).toBe(waits);
		expect(field("chatty").getAttribute("aria-describedby")).toBe(line.id);
		expect(send().disabled).toBe(false);
		// The button stands in the line's own row, the composer's controls: no
		// row is added to the box for it. It is no Send.
		expect(open()?.parentElement).toBe(line.parentElement);
		expect(open()?.type).toBe("button");
		expect(screen.queryByRole("alert")).toBeNull();
		fireEvent.click(open() as HTMLElement);
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "openInDure", id: chatty.id }]);

		// Its conversation did not load: Send is off, in the composer's words,
		// with the same button. The words stay to be changed, and Enter sends
		// none.
		const failed = t("agents.chat.loadFailed");
		await answerQuickWindow(shown({ held: "", inDure: failed }));
		expect(screen.getByRole("status").textContent).toBe(failed);
		expect(send().disabled).toBe(true);
		expect(open()).not.toBeNull();
		expect(field("chatty")).toHaveProperty("readOnly", false);
		fireEvent.keyDown(field("chatty"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "openInDure", id: chatty.id }]);

		// Nothing for Dure to do: no line, no button, and Send as it was.
		await answerQuickWindow(shown());
		expect(screen.queryByRole("status")).toBeNull();
		expect(open()).toBeNull();
		expect(send().disabled).toBe(false);
	});

	it("says a rule that holds Send for now in the composer's words alone, with no button, and what waits again once it has passed", async () => {
		const chatty: QuickRecipient = { id: "local\nchatty", name: "chatty", waits: true, kind: "prompt", files: true };
		const shown = (more: Partial<NonNullable<QuickMessageState["draft"]>> = {}) =>
			state({ recipients: [lead, chatty], chosen: chatty.id, draft: draft({ body: "Ship it", ...more }) });
		const open = () => screen.queryByRole("button", { name: t("app.menuBar.open") });
		const waits = t("agents.chat.questionRequired");
		// The session connects again while the agent waits for an answer.
		await show(shown({ held: t("agents.chat.reconnecting"), inDure: waits }));
		expect(screen.getByRole("status").textContent).toBe(t("agents.chat.reconnecting"));
		expect(open()).toBeNull();
		expect((screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement).disabled).toBe(true);
		await answerQuickWindow(shown({ inDure: waits }));
		expect(screen.getByRole("status").textContent).toBe(waits);
		expect(open()).not.toBeNull();
	});

	it("is read-only, with Send and its files as they are, while the agent's composer takes no edit of its draft, and still offers another", async () => {
		const codex: QuickRecipient = { id: "local\ncodex", name: "codex", waits: false, kind: "prompt", files: true };
		const moving = t("agents.chat.draftMovePending", { name: codex.name });
		const shown = (readOnly?: true) =>
			state({
				recipients: [lead, codex],
				chosen: codex.id,
				draft: draft({
					body: "Ship it",
					files: [file("file-1", "a.txt")],
					...(readOnly ? { readOnly, held: moving } : {}),
				}),
			});
		// Its draft is on its way between windows.
		vi.useFakeTimers();
		await show(shown(true));
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		expect(field("codex")).toHaveProperty("readOnly", true);
		expect(send().disabled).toBe(true);
		// A move that is over at once says nothing; one that lasts says so, in
		// the composer's words.
		act(() => void vi.advanceTimersByTime(CHAT_COMPOSER_REASON_SHOW_MS - 1));
		expect(screen.queryByRole("status")).toBeNull();
		act(() => void vi.advanceTimersByTime(1));
		expect(screen.getByRole("status").textContent).toBe(moving);
		fireEvent.change(field("codex"), { target: { value: "Ship it now" } });
		fireEvent.keyDown(field("codex"), { key: "Enter" });
		act(() => void vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") })).toBeNull();
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toHaveProperty("disabled", true);
		// Nothing is on its way: another can be written to.
		expect(toButton()).toHaveProperty("disabled", false);
		fireEvent.click(toButton());
		expect(screen.getByRole("listbox")).toBeTruthy();
		fireEvent.keyDown(search(), { key: "Escape" });
		// The move over, the field and Send are back by themselves, and the
		// line is gone.
		await answerQuickWindow(shown());
		expect(field("codex")).toHaveProperty("readOnly", false);
		expect(send().disabled).toBe(false);
		expect(screen.queryByRole("status")).toBeNull();
		expect(screen.getByRole("button", { name: t("agents.chat.attachmentRemove") })).toBeTruthy();
	});

	it("shows the draft that took none of its last words, so what another surface sent of it is not left in the box to send again", async () => {
		vi.useFakeTimers();
		await show(state({ draft: draft({ body: "Ship it" }) }));
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		fireEvent.change(field(), { target: { value: "Ship it now" } });
		act(() => vi.advanceTimersByTime(150));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "write", seq: 1, to: lead.id, body: "Ship it now" }]);
		// Heard while Work sent that draft: it took no edit, and stands.
		await answerQuickWindow(state({ draft: draft({ body: "Ship it", sending: true }), applied: { from: quickBoxRun(), seq: 1 } }));
		expect(field()).toHaveProperty("value", "Ship it");
		// It went, and the draft is clear: so is the box, with Send off.
		await answerQuickWindow(state({ applied: { from: quickBoxRun(), seq: 1 } }));
		expect(field()).toHaveProperty("value", "");
		expect(field()).toHaveProperty("readOnly", false);
		expect(send().disabled).toBe(true);
		fireEvent.keyDown(field(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "write", seq: 1, to: lead.id, body: "Ship it now" }]);
	});

	it("keeps words whose recipient is gone, with nobody to go to, and shows the next one picked that one's own draft", async () => {
		vi.useFakeTimers();
		await show(state({ draft: draft({ body: "Ship" }) }));
		fireEvent.change(field(), { target: { value: "Ship it" } });
		act(() => vi.advanceTimersByTime(150));
		await settleQuickWindow();
		// The one written to is gone, and the words had nobody to be kept for.
		const gone = { chosen: null, draft: null, applied: { from: quickBoxRun(), seq: 1, unwritten: true as const } };
		await answerQuickWindow(state(gone));
		expect(screen.getByDisplayValue("Ship it")).toHaveProperty("readOnly", true);
		expect(screen.getByRole("listbox")).toBeTruthy();
		await answerQuickWindow(state({ ...gone, recipients: [lead, near] }));
		expect(screen.getByDisplayValue("Ship it")).toHaveProperty("readOnly", true);
		// Another is picked: nothing of the kept words goes with the choice.
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([
			{ kind: "write", seq: 1, to: lead.id, body: "Ship it" },
			{ kind: "choose", seq: 2, id: near.id },
		]);
		await answerQuickWindow(state({ chosen: near.id, draft: draft({ body: "Fixer's own" }), applied: { from: quickBoxRun(), seq: 2 } }));
		expect(field("fixer")).toHaveProperty("value", "Fixer's own");
	});

	it("takes no Enter in a list that opened by itself, the one written to gone, until the person moves in it", async () => {
		await show();
		expect(document.activeElement).toBe(field());
		// The one written to went away under the person's hands.
		await answerQuickWindow(state({ chosen: null, draft: null }));
		expect(document.activeElement).toBe(search());
		expect(screen.getAllByRole("option").some((each) => each.getAttribute("aria-selected") === "true")).toBe(false);
		expect(search().getAttribute("aria-activedescendant")).toBeNull();
		// An Enter that was meant as Send picks nobody, opens nothing.
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(screen.getByRole("listbox")).toBeTruthy();
		// Moved in, it is a list as any other: up reaches its last row, down
		// from there its first.
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		fireEvent.keyDown(search(), { key: "ArrowUp" });
		expect(marked()).toEqual([false, false, false, false, true]);
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([true, false, false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: lead.id }]);
	});

	it("marks no row for what the person types in a list that opened by itself, since those keys were on their way to the field: Enter after them picks nobody", async () => {
		await show();
		await answerQuickWindow(state({ chosen: null, draft: null }));
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		// The rest of the sentence lands in the search field, then the Enter
		// that was meant as Send.
		fireEvent.change(search(), { target: { value: "fix" } });
		expect(options()).toHaveLength(3);
		expect(marked()).toEqual([false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		// A space alone finds every row, and marks none either.
		fireEvent.change(search(), { target: { value: " " } });
		expect(marked()).toEqual([false, false, false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(quickWindow.hide).not.toHaveBeenCalled();
		// An arrow key is theirs: from then on the list is one they are in, and
		// what they type marks the first found, as in any list.
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([true, false, false, false, false]);
		fireEvent.change(search(), { target: { value: "fix" } });
		expect(marked()).toEqual([true, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: near.id }]);
	});

	it("marks the row under the pointer only once the pointer moves, not when the list appears or shifts under a pointer at rest", async () => {
		await show();
		await answerQuickWindow(state({ chosen: null, draft: null }));
		const rows = () => screen.getAllByRole("option");
		const marked = () => rows().map((each) => each.getAttribute("aria-selected") === "true");
		// The list appeared under the pointer: a move the person did not make.
		fireEvent.mouseMove(rows()[2] as HTMLElement, { screenX: 400, screenY: 300 });
		expect(marked()).toEqual([false, false, false, false, false]);
		// Its rows shifted under it as the person typed: nor that one.
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.mouseMove(rows()[1] as HTMLElement, { screenX: 400, screenY: 300 });
		expect(marked()).toEqual([false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		// The person moves it: the row it is over is marked, and Enter picks it.
		fireEvent.mouseMove(rows()[1] as HTMLElement, { screenX: 402, screenY: 301 });
		expect(marked()).toEqual([false, true, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: far.id }]);
	});

	it("keeps the first row marked in a list the person opened while the pointer rests over another row", async () => {
		await show();
		fireEvent.keyDown(field(), { key: "Tab" });
		const rows = () => screen.getAllByRole("option");
		const marked = () => rows().map((each) => each.getAttribute("aria-selected") === "true");
		fireEvent.mouseMove(rows()[3] as HTMLElement, { screenX: 400, screenY: 300 });
		fireEvent.mouseMove(rows()[3] as HTMLElement, { screenX: 400, screenY: 300 });
		expect(marked()).toEqual([true, false, false, false, false]);
		fireEvent.mouseMove(rows()[2] as HTMLElement, { screenX: 400, screenY: 280 });
		expect(marked()).toEqual([false, false, true, false, false]);
	});

	it("marks the first row again once the box is shown again, as a box just opened does: that showing the person asked for", async () => {
		await show();
		await answerQuickWindow(state({ chosen: null, draft: null }));
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		// The pointer rested over the list in the first showing.
		fireEvent.mouseMove(screen.getAllByRole("option")[1] as HTMLElement, { screenX: 400, screenY: 300 });
		expect(marked()).toEqual([false, false, false, false, false]);
		// Esc hides the box; the person summons it again.
		fireEvent.keyDown(search(), { key: "Escape" });
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledOnce();
		await act(async () => quickWindow.shown?.());
		await answerQuickWindow(state({ chosen: null, draft: null }));
		expect(marked()).toEqual([true, false, false, false, false]);
		expect(document.activeElement).toBe(search());
		// The pointer went elsewhere while the box was hidden: the list shown
		// under it there is not a move of it either.
		fireEvent.mouseMove(screen.getAllByRole("option")[3] as HTMLElement, { screenX: 420, screenY: 360 });
		expect(marked()).toEqual([true, false, false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: lead.id }]);
	});

	it("marks the first row in a list that takes the place of the one the last showing left chosen, when no key was typed before: the person asked for this showing, and the list is what they see of it", async () => {
		await show();
		// Hidden with the lead chosen, who went away meanwhile.
		fireEvent.keyDown(field(), { key: "Escape" });
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledOnce();
		await act(async () => quickWindow.shown?.());
		expect(document.activeElement).toBe(field());
		await answerQuickWindow(state({ chosen: null, draft: null }));
		expect(document.activeElement).toBe(search());
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		expect(marked()).toEqual([true, false, false, false, false]);
		// A name typed, and Enter: the one found is picked.
		fireEvent.change(search(), { target: { value: "fixer" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: near.id }]);
	});

	it("marks no row in that list when a key was typed before the main window answered the showing: the sentence was for the one the box still showed, and its Enter picks nobody", async () => {
		await show();
		fireEvent.keyDown(field(), { key: "Escape" });
		await settleQuickWindow();
		await act(async () => quickWindow.shown?.());
		// Typed at once, for the lead the box shows as it comes up.
		fireEvent.change(field(), { target: { value: "f" } });
		await answerQuickWindow(state({ chosen: null, draft: null }));
		expect(document.activeElement).toBe(search());
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		expect(marked()).toEqual([false, false, false, false, false]);
		fireEvent.change(search(), { target: { value: "ixer" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(screen.getByRole("listbox")).toBeTruthy();
		// Shown again with nobody chosen, it is a box just opened.
		fireEvent.keyDown(search(), { key: "Escape" });
		await settleQuickWindow();
		await act(async () => quickWindow.shown?.());
		await answerQuickWindow(state({ chosen: null, draft: null }));
		expect(search()).toHaveProperty("value", "");
		expect(marked()).toEqual([true, false, false, false, false]);
	});

	it("draws the list anew each time the box is shown, the search empty and the first row marked, whatever was typed in it or marked when the box hid", async () => {
		await show(state({ chosen: null, draft: null }));
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		const again = async () => {
			fireEvent.keyDown(search(), { key: "Escape" });
			await settleQuickWindow();
			await act(async () => quickWindow.shown?.());
		};
		fireEvent.change(search(), { target: { value: "fix" } });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([false, true, false]);
		await again();
		expect(search()).toHaveProperty("value", "");
		expect(marked()).toEqual([true, false, false, false, false]);
		// From a row the arrows reached, twice in a row.
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([false, false, true, false, false]);
		await again();
		expect(marked()).toEqual([true, false, false, false, false]);
		fireEvent.keyDown(search(), { key: "ArrowUp" });
		fireEvent.keyDown(search(), { key: "ArrowUp" });
		expect(marked()).toEqual([false, false, false, true, false]);
		await again();
		expect(marked()).toEqual([true, false, false, false, false]);
		expect(document.activeElement).toBe(search());
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: lead.id }]);
	});

	it("starts over as well a list that opened by itself and that the person moved in: shown again, Enter picks the first row, not the one the arrows had reached", async () => {
		await show();
		await answerQuickWindow(state({ chosen: null, draft: null }));
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		fireEvent.keyDown(search(), { key: "ArrowUp" });
		fireEvent.keyDown(search(), { key: "ArrowUp" });
		// On the agent only Work writes to.
		expect(marked()).toEqual([false, false, false, true, false]);
		fireEvent.keyDown(search(), { key: "Escape" });
		await settleQuickWindow();
		await act(async () => quickWindow.shown?.());
		expect(marked()).toEqual([true, false, false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: lead.id }]);
	});

	it("comes up with the list closed and the keys in the field where someone is chosen, though the person had the list open when the box hid", async () => {
		await show();
		fireEvent.keyDown(field(), { key: "Tab" });
		expect(document.activeElement).toBe(search());
		// Hidden by a press beside the box, the list still open.
		fireEvent.pointerDown(document.querySelector('[data-slot="quick-message-room"]') as HTMLElement, { button: 0 });
		await settleQuickWindow();
		expect(quickWindow.hide).toHaveBeenCalledOnce();
		expect(screen.getByRole("listbox")).toBeTruthy();
		await act(async () => quickWindow.shown?.());
		expect(screen.queryByRole("listbox")).toBeNull();
		expect(document.activeElement).toBe(field());
	});

	it("keeps the mark on its row while rows come and go around it, the first row's too, and marks the first row once that row leaves the list", async () => {
		const newer: QuickRecipient = { id: "local\nnewer", name: "newer", waits: false, kind: "message", files: true };
		const listed = (recipients: QuickRecipient[]) => answerQuickWindow(state({ chosen: null, draft: null, recipients }));
		await show(state({ chosen: null, draft: null }));
		const marked = () =>
			screen
				.getAllByRole("option")
				.filter((each) => each.getAttribute("aria-selected") === "true")
				.map((each) => each.textContent);
		const fixer = t("app.menuBar.rowDetail", { name: "fixer", detail: "This computer" });
		expect(marked()).toEqual(["lead"]);
		// An agent listed above the marked row takes no mark from it.
		await listed([newer, lead, near, far, docs]);
		expect(marked()).toEqual(["lead"]);
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([fixer]);
		await listed([lead, near, far, docs]);
		expect(marked()).toEqual([fixer]);
		await listed([newer, far, docs, lead, near]);
		expect(marked()).toEqual([fixer]);
		// The arrows go on from where the row is now.
		fireEvent.keyDown(search(), { key: "ArrowUp" });
		expect(marked()).toEqual(["lead"]);
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		// Its row gone, the mark is the first row's.
		await listed([newer, far, docs, lead]);
		expect(marked()).toEqual(["newer"]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "choose", seq: 1, id: newer.id }]);
	});

	it("marks the first of those found as the person types, also where the row the arrows had reached is among them", async () => {
		await show();
		fireEvent.keyDown(field(), { key: "Tab" });
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([false, false, true, false, false]);
		fireEvent.change(search(), { target: { value: "fix" } });
		expect(marked()).toEqual([true, false, false]);
	});

	it("marks no row again in a list that opened by itself once the row the person moved to leaves it: the first row was never theirs, and Enter picks nobody", async () => {
		await show();
		await answerQuickWindow(state({ chosen: null, draft: null }));
		const marked = () => screen.getAllByRole("option").map((each) => each.getAttribute("aria-selected") === "true");
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([false, true, false, false, false]);
		await answerQuickWindow(state({ chosen: null, draft: null, recipients: [lead, far, docs] }));
		expect(marked()).toEqual([false, false, false, false]);
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		// Nor does what they type mark one, until they move in it again.
		fireEvent.change(search(), { target: { value: "fix" } });
		expect(marked()).toEqual([false, false]);
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		expect(marked()).toEqual([true, false]);
	});

	it("leaves the list open, with the keys in its search, when To is pressed while nobody is chosen", async () => {
		await show(state({ chosen: null, draft: null }));
		expect(document.activeElement).toBe(search());
		// The press leaves the focus on the button.
		act(() => toButton().focus());
		fireEvent.click(toButton());
		expect(screen.getByRole("listbox")).toBeTruthy();
		expect(document.activeElement).toBe(search());
	});

	it("gives the keys to the list's search when To opens the list, and to the field when To closes it", async () => {
		await show();
		act(() => toButton().focus());
		fireEvent.click(toButton());
		expect(document.activeElement).toBe(search());
		act(() => toButton().focus());
		fireEvent.click(toButton());
		expect(screen.queryByRole("listbox")).toBeNull();
		expect(document.activeElement).toBe(field());
	});

	it("comes up with the keys in the field, or in the list's search while nobody is chosen, whatever had the focus when the box hid", async () => {
		await show();
		const hiddenFrom = async (holder: HTMLElement | null) => {
			if (holder) act(() => holder.focus());
			else act(() => (document.activeElement as HTMLElement).blur());
			fireEvent.keyDown(holder ?? document.body, { key: "Escape" });
			await settleQuickWindow();
			// Whatever the hiding did to it.
			if (!holder) act(() => (document.activeElement as HTMLElement).blur());
			await act(async () => quickWindow.shown?.());
		};
		await hiddenFrom(toButton());
		expect(document.activeElement).toBe(field());
		await hiddenFrom(null);
		expect(document.activeElement).toBe(field());
		expect(quickWindow.hide).toHaveBeenCalledTimes(2);
		// Nobody chosen: the list is shown, and its search takes them.
		await answerQuickWindow(state({ chosen: null, draft: null }));
		await hiddenFrom(toButton());
		expect(document.activeElement).toBe(search());
		await hiddenFrom(null);
		expect(document.activeElement).toBe(search());
	});

	it("takes a key pressed with nothing holding the focus into the field, or into the list's search: an Enter or a Tab pressed on nothing does only that", async () => {
		await show();
		const adrift = () => {
			act(() => (document.activeElement as HTMLElement).blur());
			expect(document.activeElement).toBe(document.body);
		};
		adrift();
		expect(fireEvent.keyDown(document.body, { key: "a" })).toBe(true);
		expect(document.activeElement).toBe(field());
		fireEvent.change(field(), { target: { value: "Ship it" } });
		adrift();
		// Not prevented, they would act on the field that just took the focus.
		expect(fireEvent.keyDown(document.body, { key: "Enter" })).toBe(false);
		expect(document.activeElement).toBe(field());
		adrift();
		expect(fireEvent.keyDown(document.body, { key: "Tab" })).toBe(false);
		expect(document.activeElement).toBe(field());
		expect(screen.queryByRole("listbox")).toBeNull();
		await settleQuickWindow();
		expect(quickAsks().filter((ask) => ask.kind === "send")).toEqual([]);
		// The window given the focus with nothing holding it.
		adrift();
		fireEvent.focus(window);
		expect(document.activeElement).toBe(field());
		// A key pressed in the box is nobody else's.
		act(() => toButton().focus());
		fireEvent.keyDown(toButton(), { key: "a" });
		fireEvent.focus(window);
		expect(document.activeElement).toBe(toButton());
		// With the list shown, its search.
		fireEvent.click(toButton());
		adrift();
		fireEvent.keyDown(document.body, { key: "f" });
		expect(document.activeElement).toBe(search());
	});

	it("says what the agent's composer says of a send that failed, with its token", async () => {
		const codex: QuickRecipient = { id: "local\ncodex", name: "codex", waits: false, kind: "prompt", files: true };
		await show(
			state({
				recipients: [lead, codex],
				chosen: codex.id,
				draft: draft({
					body: "Ship it",
					held: "",
					failure: { message: "The agent's terminal did not take the message.", detail: "hmux_agent_prompt_refused" },
				}),
			}),
		);
		const alert = screen.getByRole("alert");
		expect(alert.textContent).toContain("The agent's terminal did not take the message.");
		expect(alert.textContent).toContain("hmux_agent_prompt_refused");
		expect(field("codex")).toHaveProperty("value", "Ship it");
		expect((screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement).disabled).toBe(true);
	});
});
