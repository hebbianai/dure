import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeamRecentRow } from "@/lib/team/client/recentAnswer";
import { t } from "./i18n";
import type { PersonalCommand, PersonalOutcome, PersonalQuery } from "./personalCommands";
import { createTalkView, type TalkController, type TalkViewOptions } from "./talkView";

const AT = new Date(2026, 11, 20, 14, 5).getTime();
const AGENT = "prn-agent";

const row: TeamRecentRow = {
	conversation: "cnv-1",
	kind: "dm",
	with: [{ principal: AGENT, kind: "agent", agentId: "agent-login", name: "login-fix" }],
	newest: { seq: 2, atMs: AT, author: AGENT, text: "A or B?", files: 0 },
	unread: 1,
	asking: 0,
	lastReadSeq: 1,
};

const message = (seq: number, body: string, more: object = {}) => ({
	id: `m-${seq}`,
	conversation: "cnv-1",
	seq,
	author: AGENT,
	body,
	createdAtMs: AT + seq * 1_000,
	...more,
});
const mine = (seq: number, body: string, more: object = {}) => message(seq, body, { author: "prn-me", ...more });
const page = (messages: object[], more = false): PersonalOutcome => ({
	result: { answer: { answer: "messages", with: { messages, more } } },
});
const DONE: PersonalOutcome = { result: { reply: { reply: "done" } } };

const settle = async () => {
	for (let turn = 0; turn < 8; turn += 1) await Promise.resolve();
};

describe("talkView", () => {
	const query = vi.fn<(query: PersonalQuery) => Promise<PersonalOutcome>>();
	const command = vi.fn<(command: PersonalCommand) => Promise<PersonalOutcome>>();
	const keep = vi.fn();
	let host: HTMLElement;
	let view: TalkController | undefined;
	let names = 0;

	const open = (options: Partial<TalkViewOptions> = {}) => {
		view = createTalkView({
			row,
			computer: "Laptop",
			query,
			command,
			keep,
			copyText: async () => true,
			now: () => AT + 60_000,
			answerId: () => {
				names += 1;
				return `answer-${names}`;
			},
			...options,
		});
		view.mount(host);
		view.setVisible(true);
	};
	const input = () => host.querySelector<HTMLTextAreaElement>("textarea")!;
	const note = () => host.querySelector<HTMLElement>(".chat__note")!;
	const words = () => [...host.querySelectorAll(".chat__messages .chat__bubble")].map((each) => each.textContent);
	const sent = (what: PersonalCommand["do"]) =>
		command.mock.calls.map(([each]) => each).filter((each) => each.do === what);
	const write = async (text: string) => {
		input().value = text;
		input().dispatchEvent(new Event("input"));
		host.querySelector<HTMLButtonElement>(".chat__send")!.click();
		await settle();
	};

	beforeEach(() => {
		names = 0;
		keep.mockReset();
		query.mockReset().mockResolvedValue(page([mine(1, "Fix it."), message(2, "A or B?")]));
		command.mockReset().mockResolvedValue(DONE);
		host = document.body.appendChild(document.createElement("div"));
	});
	afterEach(() => {
		view?.dispose();
		host.remove();
	});

	it("shows the messages, where the new ones begin, and marks them read", async () => {
		open();
		await settle();
		expect(words()).toEqual(["Fix it.", "A or B?"]);
		const lines = [...host.querySelectorAll(".chat__messages > *")].map((each) => each.textContent);
		expect(lines[0]).toBe(t("talk.day.today"));
		expect(lines[2]).toBe(t("talk.new"));
		expect(sent("mark_read")).toEqual([{ do: "mark_read", conversation: "cnv-1", seq: 2 }]);
		expect(keep).toHaveBeenCalledWith({ readAtMs: AT + 60_000, answer: expect.objectContaining({ answer: "messages" }) });

		view?.told();
		await settle();
		// Read once: nothing new was said.
		expect(sent("mark_read")).toHaveLength(1);
	});

	it("reads and marks nothing while it isn't shown", async () => {
		open();
		view?.setVisible(false);
		await settle();
		const asked = query.mock.calls.length;
		view?.told();
		await settle();
		expect(query).toHaveBeenCalledTimes(asked);
		expect(sent("mark_read")).toEqual([]);
	});

	it("sends an answer with what was read, and empties the field", async () => {
		open();
		await settle();
		await write("  B, please. ");
		expect(sent("post")).toEqual([
			{ do: "post", conversation: "cnv-1", body: "B, please.", clientId: "answer-1", readThrough: 2 },
		]);
		expect(input().value).toBe("");
		expect(note().hidden).toBe(true);
	});

	it("gives an answer back that could not be sent, and queues nothing", async () => {
		open();
		await settle();
		command.mockRejectedValue(new Error("no route"));
		await write("B, please.");
		expect(input().value).toBe("B, please.");
		expect(note().textContent).toBe(t("talk.refused.unreachable", { computer: "Laptop" }));
		expect(sent("post")).toHaveLength(1);

		// With the messages said to be old, the computer is named once.
		query.mockRejectedValue(new Error("no route"));
		view?.told();
		await settle();
		expect(note().textContent).toBe(t("talk.refused.unsent"));
		expect(host.querySelector(".chat__hint")?.textContent).toContain("Laptop");
	});

	it("sends an unconfirmed answer again under its own name, and other words under another", async () => {
		open();
		await settle();
		command.mockResolvedValue({ failed: "unavailable" });
		await write("B, please.");
		expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));
		await write("B, please.");
		await write("A, then.");
		expect(sent("post").map((each) => "clientId" in each && each.clientId)).toEqual([
			"answer-1",
			"answer-1",
			"answer-2",
		]);
	});

	it("takes an unconfirmed answer out of the field once the computer shows it has it", async () => {
		open();
		await settle();
		command.mockResolvedValue({ failed: "unavailable" });
		query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "B, please.", { clientId: "answer-1" })]));
		await write("B, please.");
		expect(input().value).toBe("");
		expect(note().hidden).toBe(true);
		expect(words()).toEqual(["A or B?", "B, please."]);
	});

	it("says what became of an answer: it waits, or why the agent didn't get it", async () => {
		const deliveries = (state: string, reason?: string) => ({ deliveries: [{ agent: AGENT, state, reason }] });
		query.mockResolvedValue(
			page([
				mine(1, "One.", deliveries("taken")),
				mine(2, "Two.", deliveries("held")),
				mine(3, "Three.", deliveries("dropped", "removed")),
				mine(4, "Four.", deliveries("refused", "a later reason")),
			]),
		);
		open();
		await settle();
		const metas = [...host.querySelectorAll(".chat__messages .chat__row")].map(
			(each) => each.querySelector(".chat__meta")?.textContent?.split(" · ")[1] ?? "",
		);
		expect(metas).toEqual([
			"",
			t("talk.waiting", { agent: "login-fix" }),
			t("talk.undelivered.removed", { agent: "login-fix" }),
			t("talk.undelivered.other", { agent: "login-fix" }),
		]);
	});

	it("shows what was read last, and how old it is, while the computer can't be reached", async () => {
		query.mockRejectedValue(new Error("no route"));
		open({
			kept: {
				readAtMs: AT,
				answer: { answer: "messages", with: { messages: [message(2, "A or B?")], more: false } },
			},
		});
		expect(words()).toEqual(["A or B?"]);
		await settle();
		expect(words()).toEqual(["A or B?"]);
		const hint = host.querySelector<HTMLElement>(".chat__hint")!;
		expect(hint.textContent).toContain("Laptop");
		expect(sent("mark_read")).toEqual([]);

		query.mockResolvedValue(page([message(2, "A or B?"), message(3, "I took B.")]));
		view?.told();
		await settle();
		expect(words()).toEqual(["A or B?", "I took B."]);
		expect(hint.hidden).toBe(true);
	});

	it("reads older messages before the first one", async () => {
		query.mockResolvedValue(page([message(2, "A or B?")], true));
		open();
		await settle();
		query.mockResolvedValue(page([mine(1, "Fix it.")]));
		const older = host.querySelector<HTMLButtonElement>(".agent-chat__older")!;
		older.click();
		await settle();
		expect(query).toHaveBeenLastCalledWith({ read: "timeline", conversation: "cnv-1", range: { before: 2 }, limit: 50 });
		expect(words()).toEqual(["Fix it.", "A or B?"]);
		expect(older.hidden).toBe(true);
	});

	it("names the files of a message, and takes no answer for an agent that is gone", async () => {
		query.mockResolvedValue(
			page([message(2, "Here.", { attachments: [{ id: "att-1", name: "report.pdf", mediaType: "application/pdf", bytes: 9 }] })]),
		);
		open({ row: { ...row, with: [{ ...row.with[0], gone: true }] } });
		await settle();
		expect(host.querySelector(".chat__file-name")?.textContent).toBe("report.pdf");
		expect(host.querySelector("textarea")).toBeNull();
		expect(host.querySelector(".chat__closed")?.textContent).toBe(t("talk.gone", { agent: "login-fix" }));
	});
});
