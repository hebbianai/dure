// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { revealLabel } from "@/lib/files/revealLabel";
import { currentLang, ensureLangLoaded, setLang, t } from "@/lib/i18n";
import {
	conversationKey,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
	type TeamPrincipal,
} from "@/lib/team/teamModel";

const clipboard = vi.hoisted(() => ({ writeText: vi.fn(async (_text: string) => {}) }));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => clipboard);
const toast = vi.hoisted(() => ({ showToast: vi.fn(), showErrorToast: vi.fn() }));
vi.mock("@/lib/toast", () => toast);
const files = vi.hoisted(() => ({ save: vi.fn(), saveFileAs: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: files.save }));
vi.mock("@/lib/ipc/system", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/system")>()),
	saveFileAs: files.saveFileAs,
}));
vi.mock("@/lib/workspace/desktop/desktopPlatform", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/desktop/desktopPlatform")>()),
	isMacPlatform: () => true,
}));

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	host.answers = false;
	useComposerDrafts.setState(useComposerDrafts.getInitialState(), true);
});

const MINA: TeamPrincipal = { kind: "person", id: "mina", name: "Mina", handle: "mina" };
const THEO: TeamPrincipal = { kind: "agent", id: "theo", name: "Theo", handle: "theo", owner: "mina", mentionableBy: "owner" };
const C = conversationKey("o", "c");
/** A conversation of two: no threads, and nobody to name. */
const GRANTED = ["message.post", "reaction.add"];

/** Whether the host keeps which message a message answers. */
const host = { answers: false };

function snapshot(messages: readonly TeamMessage[] = []): TeamChannelsSnapshot {
	return {
		viewer: "mina",
		organizations: [{ id: "o", name: "Mina", personal: true, granted: [], ...(host.answers ? { answers: true as const } : {}) }],
		organizationMembers: new Map([["o", ["mina", "theo"]]]),
		directory: new Map([
			["mina", MINA],
			["theo", THEO],
		]),
		conversations: new Map([
			[
				"o",
				[
					{
						key: C,
						conversation: { id: "c", kind: "dm", visibility: "private", lastSeq: 2 },
						lastReadSeq: 2,
						unread: 0,
						mentions: 0,
						granted: GRANTED,
					},
				],
			],
		]),
		members: new Map([[C, ["mina", "theo"]]]),
		messages: new Map([[C, messages]]),
		milestones: new Map(),
	};
}

const message = (extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: "c:1",
	conversation: "c",
	seq: 1,
	author: "theo",
	body: "The **release** can go out tomorrow.",
	mentions: [],
	clientId: "x",
	createdAtMs: 0,
	replies: 0,
	...extra,
});

function show(value: TeamMessage, extra: Partial<TeamChannelsActions> = {}, messages?: readonly TeamMessage[]) {
	const actions = { edit: vi.fn(async () => ({ taken: true })), ...extra } as unknown as TeamChannelsActions;
	render(
		<TeamChannelsProvider source={{ snapshot: snapshot(messages), actions }}>
			<TeamMessageRow
				conversation={C}
				message={value}
				grouped={false}
				granted={GRANTED}
				inThread={false}
				onOpenThread={vi.fn()}
			/>
		</TeamChannelsProvider>,
	);
	return screen.getByRole("article");
}

const menuItem = (name: string) => screen.queryByRole("menuitem", { name });

describe("copying a message", () => {
	it("copies its words as they were written, from its button, and says so there", async () => {
		show(message());
		const copy = screen.getByRole("button", { name: t("common.copy") });
		await act(async () => {
			fireEvent.click(copy);
		});
		expect(clipboard.writeText).toHaveBeenCalledWith("The **release** can go out tomorrow.");
		expect(copy.querySelector(".lucide-check")).not.toBeNull();
		expect(toast.showToast).not.toHaveBeenCalled();
	});

	it("says that the clipboard refused it", async () => {
		clipboard.writeText.mockRejectedValueOnce(new Error("denied"));
		show(message());
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("common.copy") }));
		});
		expect(toast.showErrorToast).toHaveBeenCalledWith(t("common.copyToClipboardFailed"));
	});

	it("offers none for files alone or a deleted message", () => {
		show(message({ body: "" }));
		expect(screen.queryByRole("button", { name: t("common.copy") })).toBeNull();
		cleanup();
		show(message({ body: "", deletedAtMs: 1 }));
		expect(screen.queryByRole("button", { name: t("common.copy") })).toBeNull();
	});
});

describe("a message an agent never got", () => {
	const missed = (reason: string, extra: Partial<TeamMessage> = {}) =>
		message({ author: "mina", notDelivered: [{ agent: "theo", reason }], ...extra });
	const again = () => screen.queryByRole("button", { name: t("team.notDelivered.sendAgain") });

	it.each([
		["delivery.person_prompt", "team.notDelivered.personPrompt"],
		["delivery.agent_exited", "team.notDelivered.agentExited"],
		["delivery.write_failed", "team.notDelivered.writeFailed"],
		["delivery.failed", "team.notDelivered.other"],
		["delivery.unconfirmed", "team.notDelivered.unconfirmed"],
	])("says why and sends it again on a press: %s", async (reason, key) => {
		let answer = (_: { taken: true }) => {};
		const sendAgain = vi.fn(() => new Promise<{ taken: true }>((resolve) => (answer = resolve)));
		const row = show(missed(reason), { sendAgain });
		expect(row.textContent).toContain(t(key, { agent: "Theo" }));
		fireEvent.click(again()!);
		// A second press while the first is on its way does nothing.
		fireEvent.click(again()!);
		expect(sendAgain).toHaveBeenCalledExactlyOnceWith(C, 1, "theo");
		await act(async () => answer({ taken: true }));
		expect(again()).not.toBeNull();
	});

	it("says no more of it once its words stand there again", () => {
		const first = missed("delivery.write_failed");
		const row = show(first, { sendAgain: vi.fn() }, [first, message({ id: "c:2", seq: 2, author: "mina", clientId: "again-c:1-theo" })]);
		expect(again()).toBeNull();
		expect(row.textContent).not.toContain(t("team.notDelivered.writeFailed", { agent: "Theo" }));
	});

	it("goes on saying why another agent did not get it", () => {
		const first = missed("delivery.write_failed", {
			notDelivered: [
				{ agent: "theo", reason: "delivery.write_failed" },
				{ agent: "ada", reason: "delivery.agent_exited" },
			],
		});
		const sendAgain = vi.fn(async () => ({ taken: true }) as const);
		const row = show(first, { sendAgain }, [first, message({ id: "c:2", seq: 2, author: "mina", clientId: "again-c:1-theo" })]);
		expect(row.textContent).not.toContain(t("team.notDelivered.writeFailed", { agent: "Theo" }));
		fireEvent.click(again()!);
		expect(sendAgain).toHaveBeenCalledExactlyOnceWith(C, 1, "ada");
	});

	it("is not offered in a thread whose starter, another agent, would get it twice", () => {
		const reply = (agent: string) => missed("delivery.write_failed", { id: "c:3", seq: 3, threadRoot: 2, notDelivered: [{ agent, reason: "delivery.write_failed" }] });
		const root = message({ id: "c:2", seq: 2, author: "theo" });
		const sendAgain = vi.fn();
		show(reply("ada"), { sendAgain }, [root, reply("ada")]);
		expect(again()).toBeNull();
		cleanup();
		show(reply("theo"), { sendAgain }, [root, reply("theo")]);
		expect(again()).not.toBeNull();
	});

	it("shows no receipt beside it, also once its words stand below again", () => {
		const saved = t("team.message.receipt.saved");
		expect(show(message({ author: "mina", receipt: "sent" })).textContent).toContain(saved);
		cleanup();
		const first = missed("delivery.write_failed", { receipt: "sent" });
		expect(show(first).textContent).not.toContain(saved);
		cleanup();
		const again = message({ id: "c:2", seq: 2, author: "mina", clientId: "again-c:1-theo" });
		expect(show(first, {}, [first, again]).textContent).not.toContain(saved);
	});

	it("offers it for no reason this app doesn't know, and for no one else's message or a deleted one", () => {
		const sendAgain = vi.fn();
		for (const value of [
			missed("delivery.moon_phase"),
			missed("delivery.waiting"),
			missed("delivery.write_failed", { author: "theo" }),
			missed("delivery.write_failed", { deletedAtMs: 1 }),
			missed("delivery.write_failed", { answers: { seq: 1, value: { kind: "chosen", options: [0] } as never } }),
		]) {
			show(value, { sendAgain });
			expect(again()).toBeNull();
			cleanup();
		}
		expect(show(missed("delivery.moon_phase")).textContent).toContain(t("team.notDelivered.other", { agent: "Theo" }));
	});
});

describe("a file a message carries", () => {
	const report = { id: "f1", name: "report.zip", mediaType: "application/zip", bytes: 2048, sha256: "s" };
	const readAttachment = vi.fn(async () => ({ mime: "application/zip", dataB64: "UEsDBA==" }));

	it("saves its bytes where the save dialog points, under its own name", async () => {
		files.save.mockResolvedValueOnce("/Users/mina/Desktop/report.zip");
		show(message({ attachments: [report] }), { readAttachment });
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		});
		expect(readAttachment).toHaveBeenCalledWith(C, report, 1);
		expect(files.save).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: "report.zip" }));
		expect(files.saveFileAs).toHaveBeenCalledWith("/Users/mina/Desktop/report.zip", "UEsDBA==");
	});

	it("stands between the text and the question, right above its choices", () => {
		const ask: TeamMessage["ask"] = { response: { kind: "select", minSelections: 1, maxSelections: 1, options: [{ id: "1", label: "The chart" }, { id: "2", label: "A table" }] }, state: "open" };
		const row = show(message({ author: "theo", body: "It is ready.\n\nWhich one?", attachments: [report], ask }), { readAttachment });
		const text = row.textContent ?? "";
		const places = ["It is ready.", "report.zip", "Which one?", "The chart"].map((each) => text.indexOf(each));
		expect(places).toEqual([...places].sort((a, b) => a - b));
		expect(places[0]).toBeGreaterThanOrEqual(0);
	});

	it("opens its own menu on a right-click on its chip, and the message's beside it", () => {
		const row = show(message({ attachments: [report] }), { readAttachment });
		const chip = row.querySelector('[data-slot="message-file"]') as HTMLElement;
		fireEvent.contextMenu(chip);
		expect(menuItem(t("common.save"))).not.toBeNull();
		expect(menuItem(t("common.share"))).not.toBeNull();
		// Not a file here, so not in Finder.
		expect(menuItem(revealLabel())).toBeNull();
		expect(menuItem(t("common.copy"))).toBeNull();
		fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
		cleanup();
		fireEvent.contextMenu(show(message({ attachments: [report] }), { readAttachment }));
		expect(menuItem(t("common.copy"))).not.toBeNull();
		expect(menuItem(t("common.save"))).toBeNull();
	});
});

describe("a right-click on a message", () => {
	it("offers what its buttons do, in words", async () => {
		const row = show(message({ author: "mina" }));
		fireEvent.contextMenu(row);
		expect(menuItem(t("team.message.edit"))).not.toBeNull();
		expect(menuItem(t("team.message.delete"))).not.toBeNull();
		// No thread between two.
		expect(menuItem(t("team.message.reply"))).toBeNull();
		fireEvent.click(menuItem(t("common.copy")) as HTMLElement);
		// Once the menu is closed.
		await waitFor(() => expect(toast.showToast).toHaveBeenCalledWith(t("common.copiedToClipboard")));
		expect(clipboard.writeText).toHaveBeenCalledWith("The **release** can go out tomorrow.");
	});

	it("offers an agent's message to copy, and nothing that is the author's", () => {
		fireEvent.contextMenu(show(message()));
		expect(menuItem(t("common.copy"))).not.toBeNull();
		expect(menuItem(t("team.message.edit"))).toBeNull();
		expect(menuItem(t("team.message.delete"))).toBeNull();
	});

	it("leaves the field the focus when Edit is chosen", async () => {
		const row = show(message({ author: "mina" }));
		fireEvent.contextMenu(row);
		fireEvent.click(menuItem(t("team.message.edit")) as HTMLElement);
		const field = await screen.findByRole("textbox", { name: t("team.message.editLabel") });
		expect(document.activeElement).toBe(field);
		// Its own right-click is the field's while it is edited.
		fireEvent.contextMenu(row);
		expect(screen.queryByRole("menu")).toBeNull();
	});

	it("is the link's on a link in it, also from inside the link's open menu", () => {
		const row = show(message({ author: "mina", body: "See [the notes](https://example.com/notes)." }));
		fireEvent.contextMenu(screen.getByRole("button", { name: "the notes" }));
		expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
			t("common.openLink"),
			t("common.copyLink"),
		]);
		fireEvent.contextMenu(menuItem(t("common.copyLink")) as HTMLElement);
		expect(menuItem(t("team.message.edit"))).toBeNull();
		fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
		// Beside it, the message's own.
		fireEvent.contextMenu(row);
		expect(menuItem(t("team.message.edit"))).not.toBeNull();
		expect(menuItem(t("common.copyLink"))).toBeNull();
	});

	it("is the system's on words the person selected", () => {
		const row = show(message());
		const selection = {
			isCollapsed: false,
			rangeCount: 1,
			getRangeAt: () => ({ getClientRects: () => [{ left: 0, top: 0, right: 100, bottom: 20 }] }),
			toString: () => "release",
			removeAllRanges: vi.fn(),
		};
		const read = vi.spyOn(document, "getSelection").mockReturnValue(selection as unknown as Selection);
		fireEvent.pointerDown(row, { button: 2, clientX: 10, clientY: 10 });
		const kept = fireEvent.contextMenu(row);
		expect(screen.queryByRole("menu")).toBeNull();
		// Not prevented: the system's menu opens.
		expect(kept).toBe(true);
		// Beside them, the message's own menu.
		fireEvent.pointerDown(row, { button: 2, clientX: 300, clientY: 10 });
		fireEvent.contextMenu(row);
		expect(screen.queryByRole("menu")).not.toBeNull();
		expect(selection.removeAllRanges).not.toHaveBeenCalled();
		read.mockRestore();
	});

	it("tells selected words from the link's menu drawn over them, and from a key press after", () => {
		show(message({ body: "See [the notes](https://example.com/notes)." }));
		const link = screen.getByRole("button", { name: "the notes" });
		const selection = {
			isCollapsed: false,
			rangeCount: 1,
			getRangeAt: () => ({ getClientRects: () => [{ left: 0, top: 0, right: 100, bottom: 20 }] }),
			toString: () => "See the notes",
			removeAllRanges: vi.fn(),
		};
		const read = vi.spyOn(document, "getSelection").mockReturnValue(selection as unknown as Selection);
		// On the words: the system's menu.
		fireEvent.pointerDown(link, { button: 2, clientX: 10, clientY: 10 });
		expect(fireEvent.contextMenu(link)).toBe(true);
		expect(screen.queryByRole("menu")).toBeNull();
		// That press is over: a key opens the link's menu.
		fireEvent.keyDown(link, { key: "F10", shiftKey: true });
		const copy = menuItem(t("common.copyLink")) as HTMLElement;
		expect(copy).not.toBeNull();
		// Neither the system's menu nor the message's opens from inside it.
		fireEvent.pointerDown(copy, { button: 2, clientX: 10, clientY: 10 });
		expect(fireEvent.contextMenu(copy)).toBe(false);
		expect(menuItem(t("common.copy"))).toBeNull();
		read.mockRestore();
	});

	it("takes away the word the press selected for the system's menu", () => {
		const row = show(message());
		const selection = {
			isCollapsed: true,
			rangeCount: 0,
			toString: () => "",
			removeAllRanges: vi.fn(),
		};
		const read = vi.spyOn(document, "getSelection").mockReturnValue(selection as unknown as Selection);
		fireEvent.pointerDown(row, { button: 2, clientX: 10, clientY: 10 });
		Object.assign(selection, { isCollapsed: false, toString: () => "release" });
		fireEvent.contextMenu(row);
		expect(selection.removeAllRanges).toHaveBeenCalled();
		expect(screen.queryByRole("menu")).not.toBeNull();
		read.mockRestore();
	});

	it("is the system's on a message that offers nothing", () => {
		const row = show(message({ body: "", deletedAtMs: 1 }));
		expect(fireEvent.contextMenu(row)).toBe(true);
		expect(screen.queryByRole("menu")).toBeNull();
	});
});

/** The conversation's messages above its box, as Work shows them. */
function converse(messages: readonly TeamMessage[]) {
	const post = vi.fn(async () => ({ taken: true as const }));
	const actions = { post, show: vi.fn(), closeRefused: vi.fn() } as unknown as TeamChannelsActions;
	render(
		<TeamChannelsProvider source={{ snapshot: snapshot(messages), actions }}>
			{messages.map((each) => (
				<TeamMessageRow
					key={each.seq}
					conversation={C}
					message={each}
					grouped={false}
					granted={GRANTED}
					inThread={false}
					onOpenThread={vi.fn()}
				/>
			))}
			<TeamComposer conversation={C} granted={GRANTED} placeholder="Message Theo" />
		</TeamChannelsProvider>,
	);
	return { post, field: screen.getByRole("textbox", { name: "Message Theo" }) as HTMLTextAreaElement };
}

const TALK = [
	message({ body: "The login work is split in three." }),
	message({ id: "c:2", seq: 2, clientId: "y", body: "The release can go out **tomorrow** or wait until Monday." }),
];
const quoteInBox = () => document.querySelector('[data-slot="team-reply-to"] [data-slot="team-quote"]')?.textContent;

describe("replying to one message", () => {
	it("is offered only where the host keeps which message is answered", () => {
		converse(TALK);
		expect(screen.queryByRole("button", { name: t("team.message.answer") })).toBeNull();
		fireEvent.contextMenu(screen.getAllByRole("article")[0]);
		expect(menuItem(t("team.message.answer"))).toBeNull();
	});

	it("quotes the message in the box, where the person goes on, and sends which one it was", async () => {
		host.answers = true;
		const { post, field } = converse(TALK);
		fireEvent.click(screen.getAllByRole("button", { name: t("team.message.answer") })[0]);
		// The same line as above a sent reply, behind the mark that says what it is for.
		expect(quoteInBox()).toBe(t("team.message.quote", { name: "Theo", words: "The login work is split in three." }));
		expect(screen.getByRole("img", { name: t("team.message.answer") })).toBeTruthy();
		expect(document.activeElement).toBe(field);
		// A press on it goes to the message; the reply stays as it is, and the
		// focus in the box, where the person is writing.
		const inBox = document.querySelector('[data-slot="team-reply-to"] [data-slot="team-quote"]') as HTMLElement;
		inBox.focus();
		fireEvent.click(inBox);
		expect(useChannelsView.getState().messageJump).toMatchObject({ conversation: C, seq: 1, focusStays: true });
		expect(document.activeElement).toBe(field);
		useChannelsView.setState({ messageJump: null });
		expect(quoteInBox()).toBe(t("team.message.quote", { name: "Theo", words: "The login work is split in three." }));
		// Another one picked takes its place.
		fireEvent.contextMenu(screen.getAllByRole("article")[1]);
		fireEvent.click(menuItem(t("team.message.answer")) as HTMLElement);
		await waitFor(() =>
			expect(quoteInBox()).toBe(
				t("team.message.quote", { name: "Theo", words: "The release can go out tomorrow or wait until Monday." }),
			),
		);
		fireEvent.change(field, { target: { value: "Tomorrow at nine." } });
		await act(async () => {
			fireEvent.keyDown(field, { key: "Enter" });
		});
		expect(post).toHaveBeenCalledWith(C, { body: "Tomorrow at nine.", mentions: [], files: [], answers: 2 }, undefined);
		// Sent: the next message replies to none.
		expect(quoteInBox()).toBeUndefined();
	});

	it("lets the quote go by its button or Esc, and keeps the words", () => {
		host.answers = true;
		const { field } = converse(TALK);
		fireEvent.click(screen.getAllByRole("button", { name: t("team.message.answer") })[0]);
		fireEvent.change(field, { target: { value: "Who checks it?" } });
		fireEvent.click(screen.getByRole("button", { name: t("team.composer.replyDrop") }));
		expect(quoteInBox()).toBeUndefined();
		expect(field.value).toBe("Who checks it?");
		expect(document.activeElement).toBe(field);
		fireEvent.click(screen.getAllByRole("button", { name: t("team.message.answer") })[0]);
		fireEvent.keyDown(field, { key: "Escape" });
		expect(quoteInBox()).toBeUndefined();
		expect(field.value).toBe("Who checks it?");
	});

	it("picks the newest message with Up in an empty box, and leaves Up alone in words", () => {
		host.answers = true;
		const { field } = converse(TALK);
		fireEvent.change(field, { target: { value: "two\nlines" } });
		fireEvent.keyDown(field, { key: "ArrowUp" });
		expect(quoteInBox()).toBeUndefined();
		fireEvent.change(field, { target: { value: "" } });
		fireEvent.keyDown(field, { key: "ArrowUp" });
		expect(quoteInBox()).toBe(
			t("team.message.quote", { name: "Theo", words: "The release can go out tomorrow or wait until Monday." }),
		);
	});

	it("sends no reply to a message that was deleted meanwhile", async () => {
		host.answers = true;
		useComposerDrafts.getState().change(`${C}:`, () => ({ answers: { seq: 1 } }));
		const { post, field } = converse([message({ body: "", deletedAtMs: 5 })]);
		expect(quoteInBox()).toBeUndefined();
		fireEvent.change(field, { target: { value: "Still there?" } });
		await act(async () => {
			fireEvent.keyDown(field, { key: "Enter" });
		});
		expect(post).toHaveBeenCalledWith(C, { body: "Still there?", mentions: [], files: [], answers: undefined }, undefined);
	});
});

describe("a message that replies to one", () => {
	const quote = () => document.querySelector('[data-slot="team-quote"]')?.textContent;
	const reply = (extra: Partial<TeamMessage> = {}) =>
		message({ id: "c:3", seq: 3, clientId: "z", author: "mina", body: "Who checks the help page?", answers: { seq: 1 }, ...extra });

	it("shows whose it was and its first words above its own", () => {
		converse([TALK[0], reply()]);
		expect(quote()).toBe(t("team.message.quote", { name: "Theo", words: "The login work is split in three." }));
	});

	it("says that the answered message was deleted", () => {
		converse([message({ body: "", deletedAtMs: 5 }), reply()]);
		expect(quote()).toBe(t("team.message.deleted"));
	});

	it("shows no quote on what was chosen on a question's card, which shows it", () => {
		converse([TALK[0], reply({ body: "", answers: { seq: 1, value: { kind: "fields", values: [{ id: "when", value: "Monday" }] } } })]);
		expect(quote()).toBeUndefined();
	});

	it("says only that it is an earlier one when it was not read here", () => {
		converse([reply()]);
		expect(quote()).toBe(t("team.message.quoteEarlier"));
	});

	it("goes to the message its quote names on a press, also to one that is deleted or was not read here", () => {
		const asked = () => useChannelsView.getState().messageJump;
		for (const before of [[TALK[0]], [message({ body: "", deletedAtMs: 5 })], []]) {
			useChannelsView.setState({ messageJump: null });
			converse([...before, reply()]);
			const line = document.querySelector('[data-slot="team-quote"]') as HTMLElement;
			// A button named by what it says.
			expect(screen.getByRole("button", { name: quote() ?? "" })).toBe(line);
			fireEvent.click(line);
			expect(asked()).toMatchObject({ conversation: C, seq: 1, focusStays: false });
			cleanup();
		}
		useChannelsView.setState({ messageJump: null });
	});
});

describe("reacting to a message", () => {
	it("sizes the quick-reaction bar to its emojis instead of the icon button's trigger width", async () => {
		const react = vi.fn(async () => ({ taken: true as const }));
		show(message(), { react });
		const trigger = screen.getByRole("button", { name: t("team.message.react") });
		fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
		const menu = await screen.findByRole("menu");
		expect(menu.className).toContain("w-auto");
		expect(menu.className).not.toContain("w-(--radix-dropdown-menu-trigger-width)");
		const items = screen.getAllByRole("menuitem");
		expect(items).toHaveLength(6);
		for (const item of items) {
			expect(item.className).toContain("shrink-0");
			expect(item.className).toContain("size-7");
		}
		fireEvent.click(items[0]);
		await waitFor(() => expect(react).toHaveBeenCalledWith(C, 1, "👍", true));
	});
});

describe("changing my message to an agent", () => {
	beforeAll(async () => {
		const previous = currentLang();
		await ensureLangLoaded("en");
		setLang("en");
		return () => setLang(previous);
	});

	it.each([
		["a human conversation", {}, false],
		["a mention without delivery permission", { mentions: ["theo"] }, false],
		["a channel mention", { mentions: ["theo"], agentDelivery: { previouslyTaken: false } }, true],
		["an agent thread with the root off screen", { threadRoot: 1, seq: 5, agentDelivery: { previouslyTaken: false } }, true],
		["a failed start", { receipt: "sent", notDelivered: [{ agent: "theo", reason: "delivery.failed" }] }, false],
		["a direct delivery", { receipt: "read", agentDelivery: { previouslyTaken: false } }, true],
		["an older host", { receipt: "read" }, false],
		["a busy agent", { agentDelivery: { previouslyTaken: false }, notDelivered: [{ agent: "theo", reason: "agent.step" }] }, true],
	] as const)("explains where the text goes for %s", (_, extra, expected) => {
		show(message({ author: "mina", ...extra }));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.edit") }));
		const hint = screen.getByText((text) => text.includes(t("team.message.editHint")));
		expect(hint.textContent?.includes(t("team.message.agentEditHint"))).toBe(expected);
	});

	it.each(["sent", "waits", "read", "answered"] as const)("confirms deletion after %s", (receipt) => {
		show(message({ author: "mina", receipt }));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.delete") }));
		if (receipt === "read" || receipt === "answered") {
			expect(screen.getByText(t("team.message.deleteAfterRead"))).toBeTruthy();
		} else {
			expect(screen.getByText(t("team.message.deleteQuestion"))).toBeTruthy();
		}
	});

	it("does not treat a held message as read", () => {
		show(message({ author: "mina", receipt: "read", notDelivered: [{ agent: "theo", reason: "agent.step" }] }));
		fireEvent.click(screen.getByRole("button", { name: t("team.message.delete") }));
		expect(screen.getByText(t("team.message.deleteQuestion"))).toBeTruthy();
	});

	it("follows the current receipt and the earlier read through an edit and retraction", async () => {
		const edit = vi.fn(async () => ({ taken: true }));
		const actions = { edit } as unknown as TeamChannelsActions;
		const row = (extra: Partial<TeamMessage>) => (
			<TeamChannelsProvider source={{ snapshot: snapshot(), actions }}>
				<TeamMessageRow conversation={C} message={message({ author: "mina", ...extra })} grouped={false}
					granted={GRANTED} inThread={false} onOpenThread={vi.fn()} />
			</TeamChannelsProvider>
		);
		const { rerender } = render(row({ receipt: "read" }));
		expect(screen.getByText(t("team.message.receipt.read"))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("team.message.edit") }));
		const field = screen.getByRole("textbox");
		fireEvent.change(field, { target: { value: "Revised" } });
		fireEvent.keyDown(field, { key: "Enter" });
		await waitFor(() => expect(screen.queryByRole("textbox")).toBeNull());
		expect(edit).toHaveBeenCalledWith(C, 1, "Revised");
		const revised = { body: "Revised", editedAtMs: 5, agentDelivery: { previouslyTaken: true } };
		rerender(row({ ...revised, receipt: "sent" }));
		expect(screen.getByText(t("team.message.receipt.saved"))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("team.message.delete") }));
		expect(screen.getByText(t("team.message.deleteAfterRead"))).toBeTruthy();
		rerender(row({ ...revised, receipt: "read" }));
		expect(screen.getByText(t("team.message.receipt.read"))).toBeTruthy();
		for (const retractionTaken of [false, true]) {
			rerender(row({ body: "", deletedAtMs: 6, agentDelivery: { previouslyTaken: true, retractionTaken } }));
			expect(screen.getByText(t(retractionTaken ? "team.message.retractionTaken" : "team.message.retractionPending"))).toBeTruthy();
			expect(screen.queryByText(t("team.message.deleted"))).toBeNull();
		}
	});
});
