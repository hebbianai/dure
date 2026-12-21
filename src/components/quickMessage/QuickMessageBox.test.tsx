// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QuickMessageBox } from "@/components/quickMessage/QuickMessageBox";
import { t } from "@/lib/i18n";
import type { QuickMessageAsk, QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";

const lead: QuickRecipient = { id: "local\nlead", name: "lead", waits: true, kind: "message", files: true };
const near: QuickRecipient = { id: "local\nfixer", name: "fixer", detail: "This computer", waits: false, kind: "message", files: true };
const far: QuickRecipient = { id: "studio\nfixer", name: "fixer", detail: "studio-2", waits: true, kind: "message", files: true };
const docs: QuickRecipient = { id: "local\ndocs", name: "docs", waits: false, kind: "opensInDure", files: false };

const state = (more: Partial<QuickMessageState> = {}): QuickMessageState => ({
	host: "host-1",
	rev: 1,
	recipients: [lead, near, far, docs],
	chosen: lead.id,
	draft: { body: "", files: [], sending: false },
	applied: { from: "", seq: 0 },
	...more,
});

function show(first: QuickMessageState = state()) {
	const asked: QuickMessageAsk[] = [];
	const port = { tell: vi.fn((ask: QuickMessageAsk) => asked.push(ask)), hide: vi.fn() };
	const view = render(<QuickMessageBox me="box-1" state={first} port={port} shown={1} />);
	return {
		port,
		asked,
		update: (next: QuickMessageState) =>
			view.rerender(<QuickMessageBox me="box-1" state={next} port={port} shown={1} />),
	};
}

const field = (name = "lead") =>
	screen.getByPlaceholderText(t("team.composer.placeholder", { name })) as HTMLTextAreaElement;
const search = () => screen.getByRole("combobox", { name: t("app.quickMessage.findAgent") });
const options = () => screen.getAllByRole("option").map((each) => each.textContent);
const openList = () => fireEvent.click(screen.getByRole("button", { expanded: false }));

afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("the quick message box (#3098)", () => {
	it("shows whom it writes to and their draft, and sends the words typed on Enter", () => {
		const box = show(state({ draft: { body: "From Work", files: [], sending: false } }));
		expect(field()).toHaveProperty("value", "From Work");
		fireEvent.change(field(), { target: { value: "Ship it" } });
		fireEvent.keyDown(field(), { key: "Enter" });
		expect(box.asked).toEqual([{ kind: "send", seq: 2, to: lead.id, body: "Ship it" }]);
	});

	it("sends what is typed after a pause, numbered in order", () => {
		vi.useFakeTimers();
		const box = show();
		fireEvent.change(field(), { target: { value: "Sh" } });
		fireEvent.change(field(), { target: { value: "Ship" } });
		act(() => vi.advanceTimersByTime(150));
		expect(box.asked).toEqual([{ kind: "write", seq: 2, to: lead.id, body: "Ship" }]);
	});

	it("is read-only while its words are on their way, and says why a post was refused", () => {
		const box = show(state({ draft: { body: "Ship it", files: [], sending: true } }));
		expect(field()).toHaveProperty("readOnly", true);
		box.update(state({ rev: 2, draft: { body: "Ship it", files: [], sending: false, notice: { reason: "denied" } } }));
		expect(field()).toHaveProperty("readOnly", false);
		const alert = screen.getByRole("alert");
		fireEvent.click(within(alert).getByRole("button", { name: t("common.close") }));
		expect(box.asked).toEqual([{ kind: "dismiss", to: lead.id }]);
	});

	it("closes the list on Esc first, then hides the box", () => {
		const box = show();
		openList();
		fireEvent.keyDown(search(), { key: "Escape" });
		expect(screen.queryByRole("listbox")).toBeNull();
		expect(box.port.hide).not.toHaveBeenCalled();
		fireEvent.keyDown(field(), { key: "Escape" });
		expect(box.port.hide).toHaveBeenCalledOnce();
	});

	it("finds an agent by name, and picks it with the arrows and Enter", () => {
		const box = show();
		fireEvent.keyDown(field(), { key: "Tab" });
		fireEvent.change(search(), { target: { value: "fix" } });
		expect(options()).toEqual([
			t("app.menuBar.rowDetail", { name: "fixer", detail: "This computer" }),
			t("app.menuBar.rowDetail", { name: "fixer", detail: "studio-2" }),
			t("app.quickMessage.newAgent"),
		]);
		fireEvent.keyDown(search(), { key: "ArrowDown" });
		fireEvent.keyDown(search(), { key: "Enter" });
		expect(box.asked).toEqual([{ kind: "choose", seq: 1, id: far.id }]);
		// Until the main window has it, nothing of another's is shown or written.
		expect(field("fixer")).toHaveProperty("readOnly", true);
		fireEvent.change(field("fixer"), { target: { value: "x" } });
		expect(box.asked).toHaveLength(1);
	});

	it("says when no agent has that name", () => {
		show();
		openList();
		fireEvent.change(search(), { target: { value: "nobody" } });
		expect(screen.getByText(t("app.quickMessage.noMatch"))).toBeTruthy();
		expect(options()).toEqual([t("app.quickMessage.newAgent")]);
	});

	it("opens in Dure an agent only Work writes to, and never chooses it", () => {
		const box = show();
		openList();
		const greyed = screen.getAllByRole("option").find((each) => each.textContent?.includes("docs"));
		expect(greyed?.getAttribute("aria-disabled")).toBe("true");
		expect(greyed?.textContent).toContain(t("app.quickMessage.opensInDure"));
		fireEvent.click(greyed as HTMLElement);
		expect(box.asked).toEqual([{ kind: "openInDure", id: docs.id }]);
	});

	it("lists whom to write to while nobody is chosen, and offers only New agent with no agents", () => {
		const box = show(state({ recipients: [], chosen: null, draft: null }));
		expect(options()).toEqual([t("app.quickMessage.newAgent")]);
		fireEvent.keyDown(search(), { key: "Enter" });
		expect(box.asked).toEqual([{ kind: "newAgent" }]);
	});

	it("shows the files the main window holds and takes one away by its id", () => {
		const box = show(
			state({
				draft: {
					body: "",
					files: [
						{ id: "file-1", fileName: "a.txt", mediaType: "text/plain", bytes: 4 },
						{ id: "file-2", fileName: "b.txt", mediaType: "text/plain", bytes: 4 },
					],
					sending: false,
				},
			}),
		);
		const [first] = screen.getAllByRole("button", { name: t("agents.chat.attachmentRemove") });
		fireEvent.click(first as HTMLElement);
		expect(box.asked).toEqual([{ kind: "detach", to: lead.id, id: "file-1" }]);
	});

	it("shows the message the draft answers, with the way to let it go", () => {
		const box = show(
			state({
				draft: { body: "Yes", files: [], sending: false, quote: { is: "words", name: "lead", words: "Shall I ship?" } },
			}),
		);
		expect(screen.getByText(t("team.message.quote", { name: "lead", words: "Shall I ship?" }))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.replyDrop") }));
		expect(box.asked).toEqual([{ kind: "unquote", to: lead.id }]);
	});
});
