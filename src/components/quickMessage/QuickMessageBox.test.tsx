// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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

	it("is read-only while its words are on their way, and says why a post was refused", async () => {
		await show(state({ draft: draft({ body: "Ship it", sending: true }) }));
		expect(field()).toHaveProperty("readOnly", true);
		await answerQuickWindow(state({ draft: draft({ body: "Ship it", notice: { reason: "denied" } }) }));
		expect(field()).toHaveProperty("readOnly", false);
		fireEvent.click(within(screen.getByRole("alert")).getByRole("button", { name: t("common.close") }));
		await settleQuickWindow();
		expect(quickAsks()).toEqual([{ kind: "dismiss", to: lead.id }]);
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
		// Until the main window has it, nothing of another's is shown or written.
		expect(field("fixer")).toHaveProperty("readOnly", true);
		fireEvent.change(field("fixer"), { target: { value: "x" } });
		await settleQuickWindow();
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

	it("is read-only, with Send and its files as they are, while the agent's composer takes no edit of its draft, and still offers another", async () => {
		const codex: QuickRecipient = { id: "local\ncodex", name: "codex", waits: false, kind: "prompt", files: true };
		const shown = (readOnly?: true) =>
			state({
				recipients: [lead, codex],
				chosen: codex.id,
				draft: draft({ body: "Ship it", files: [file("file-1", "a.txt")], ...(readOnly ? { readOnly } : {}) }),
			});
		// Its draft is on its way between windows.
		await show(shown(true));
		const send = () => screen.getByRole("button", { name: t("agents.chat.send") }) as HTMLButtonElement;
		expect(field("codex")).toHaveProperty("readOnly", true);
		expect(send().disabled).toBe(true);
		// As in the composer, with no words for it.
		expect(screen.queryByRole("status")).toBeNull();
		fireEvent.change(field("codex"), { target: { value: "Ship it now" } });
		fireEvent.keyDown(field("codex"), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(screen.queryByRole("button", { name: t("agents.chat.attachmentRemove") })).toBeNull();
		expect(screen.getByRole("button", { name: t("team.composer.attach") })).toHaveProperty("disabled", true);
		// Nothing is on its way: another can be written to.
		expect(toButton()).toHaveProperty("disabled", false);
		fireEvent.click(toButton());
		expect(screen.getByRole("listbox")).toBeTruthy();
		fireEvent.keyDown(search(), { key: "Escape" });
		// The move over, the field and Send are back by themselves.
		await answerQuickWindow(shown());
		expect(field("codex")).toHaveProperty("readOnly", false);
		expect(send().disabled).toBe(false);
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

	it("marks no row in a list that takes the place of the one the last showing left chosen: the box came up with them chosen, and the keys were meant for them", async () => {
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
		expect(marked()).toEqual([false, false, false, false, false]);
		// What was typed for the one the box showed, and its Enter, picks nobody.
		fireEvent.change(search(), { target: { value: "f" } });
		fireEvent.keyDown(search(), { key: "Enter" });
		await settleQuickWindow();
		expect(quickAsks()).toEqual([]);
		expect(screen.getByRole("listbox")).toBeTruthy();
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
