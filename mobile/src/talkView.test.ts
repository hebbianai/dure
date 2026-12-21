import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { t } from "./i18n";
import type { PersonalCommand, PersonalOutcome, PersonalQuery } from "./personalCommands";
import type { Draft } from "./personalKept";
import { createTalkView, type TalkController, type TalkViewOptions } from "./talkView";

const AT = new Date(2026, 11, 20, 14, 5).getTime();
const AGENT = "prn-agent";

const row: TeamRecentConversation = {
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
	for (let turn = 0; turn < 40; turn += 1) await Promise.resolve();
};

describe("talkView", () => {
	const query = vi.fn<(query: PersonalQuery) => Promise<PersonalOutcome>>();
	const command = vi.fn<(command: PersonalCommand) => Promise<PersonalOutcome>>();
	const keep = vi.fn();
	let host: HTMLElement;
	let view: TalkController | undefined;
	let names = 0;
	/** What is kept of the field between two openings. */
	let left: Draft | undefined;

	const open = (options: Partial<TalkViewOptions> = {}) => {
		view = createTalkView({
			row,
			computer: "Laptop",
			query,
			command,
			keep,
			draft: {
				read: () => left,
				write: (draft) => {
					left = draft.text.trim() === "" ? undefined : draft;
				},
			},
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
		left = undefined;
		keep.mockReset();
		query.mockReset().mockResolvedValue(page([mine(1, "Fix it."), message(2, "A or B?")]));
		command.mockReset().mockResolvedValue(DONE);
		host = document.body.appendChild(document.createElement("div"));
	});
	afterEach(() => {
		view?.dispose();
		host.remove();
		vi.useRealTimers();
	});

	it("clears a delivery wait between watch notices and stops rereading", async () => {
		vi.useFakeTimers();
		query.mockResolvedValueOnce(page([mine(1, "While you work", {
			notDelivered: [{ agent: AGENT, limit: "agent.step" }],
		})]));
		open();
		await settle();
		expect(host.textContent).toContain("reads this when its current step ends");
		query.mockResolvedValue(page([mine(1, "While you work")]));
		await vi.advanceTimersByTimeAsync(6_000);
		expect(query).toHaveBeenCalledTimes(2);
		expect(host.textContent).not.toContain("reads this when its current step ends");
		await vi.advanceTimersByTimeAsync(60_000);
		expect(query).toHaveBeenCalledTimes(2);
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

	it("shows the computer's hold and a plain fallback for a newer reason", async () => {
		query.mockResolvedValue(
			page([
				mine(1, "First", {
					notDelivered: [{ agent: AGENT, limit: "agent.step" }],
				}),
				mine(2, "Second", {
					notDelivered: [{ agent: AGENT, limit: "agent.approval" }],
				}),
				mine(3, "Third", {
					notDelivered: [{ agent: AGENT, limit: "agent.question" }],
				}),
				mine(4, "Fourth", {
					notDelivered: [{ agent: AGENT, limit: "agent.newer" }],
				}),
			]),
		);
		open();
		await settle();
		for (const reason of ["step", "approval", "question", "other"]) {
			expect(host.textContent).toContain(
				t(`talk.delivery.${reason}`, { agent: "login-fix" }),
			);
		}
		expect(host.textContent).not.toContain("agent.newer");
		query.mockResolvedValue(page([mine(1, "First")]));
		view?.told();
		await settle();
		expect(host.textContent).not.toContain(
			t("talk.delivery.step", { agent: "login-fix" }),
		);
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

	it("sends an unconfirmed answer again under its own name, and other words under another once it isn't there", async () => {
		open();
		await settle();
		command.mockResolvedValue({ failed: "unavailable" });
		await write("B, please.");
		expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));
		await write("B, please.");
		query.mockRejectedValueOnce(new Error("no route"));
		await write("A, then.");
		// Not known whether the first one arrived: nothing goes out.
		expect(sent("post")).toHaveLength(2);
		expect(input().value).toBe("A, then.");
		await write("A, then.");
		const [first, again, other] = sent("post").map((each) => "clientId" in each && each.clientId);
		expect(again).toBe(first);
		expect(other).not.toBe(first);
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

	it("sends only what was added to an answer that had arrived, so the agent gets it once", async () => {
		open();
		await settle();
		command.mockResolvedValueOnce({ failed: "unavailable" });
		query.mockRejectedValueOnce(new Error("no route"));
		await write("B, please.");
		query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "B, please.", { clientId: "answer-1" })]));
		await write("B, please.\nAnd a test.");
		expect(sent("post").map((each) => "body" in each && each.body)).toEqual(["B, please.", "And a test."]);
	});

	it("sends what was in the field at the press, and not what is typed while it checks", async () => {
		open();
		await settle();
		command.mockResolvedValueOnce({ failed: "unavailable" });
		query.mockRejectedValueOnce(new Error("no route"));
		await write("B, please.");
		let read: (outcome: PersonalOutcome) => void = () => {};
		query.mockImplementationOnce(() => new Promise((resolve) => (read = resolve)));
		await write("A, then.");
		expect(host.querySelector(".chat__outgoing .chat__bubble")?.textContent).toBe("A, then.");
		expect(left).toMatchObject({ text: "A, then.", answer: { clientId: "answer-1" } });
		input().value = "And al";
		read(page([message(2, "A or B?")]));
		await settle();
		expect(sent("post").map((each) => "body" in each && each.body)).toEqual(["B, please.", "A, then."]);
		expect(input().value).toBe("And al");
	});

	it("keeps what is typed as it is typed", async () => {
		open();
		await settle();
		input().value = "B, pl";
		input().dispatchEvent(new Event("input"));
		expect(left).toEqual({ text: "B, pl" });
	});

	it("doesn't send a changed answer by itself when the first one had arrived", async () => {
		open();
		await settle();
		command.mockResolvedValueOnce({ failed: "unavailable" });
		query.mockRejectedValueOnce(new Error("no route"));
		await write("B, please.");
		query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "B, please.", { clientId: "answer-1" })]));
		await write("B, but only on main.");
		expect(sent("post")).toHaveLength(1);
		expect(input().value).toBe("B, but only on main.");
		expect(note().textContent).toBe(t("talk.refused.arrived"));
		// Having seen it, the person decides.
		await write("B, but only on main.");
		expect(sent("post")).toHaveLength(2);
	});

	it("shows an answer the computer took until a read brings it", async () => {
		open();
		await settle();
		query.mockRejectedValue(new Error("no route"));
		await write("B, please.");
		const waiting = () => [...host.querySelectorAll(".chat__outgoing .chat__bubble")].map((each) => each.textContent);
		expect(waiting()).toEqual(["B, please."]);
		expect(input().value).toBe("");
		query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "B, please.", { clientId: "answer-1" })]));
		view?.told();
		await settle();
		expect(waiting()).toEqual([]);
		expect(words()).toEqual(["A or B?", "B, please."]);
	});

	it("keeps an answer the person left while it was being sent, with its name", async () => {
		open();
		await settle();
		let answer: (outcome: PersonalOutcome) => void = () => {};
		command.mockImplementation((each) =>
			each.do === "post" ? new Promise((resolve) => (answer = resolve)) : Promise.resolve(DONE),
		);
		await write("B, please.");
		input().value = "And a test.";
		view?.dispose();
		answer({ failed: "unavailable" });
		await settle();

		host.replaceChildren();
		command.mockResolvedValue(DONE);
		open();
		await settle();
		expect(input().value).toBe("B, please.\nAnd a test.");
		expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));
		await write("B, please.");
		expect(sent("post").map((each) => "clientId" in each && each.clientId)).toEqual(["answer-1", "answer-1"]);
		expect(left).toBeUndefined();
	});

	it("keeps only what was typed since, when the answer left on its way was taken", async () => {
		open();
		await settle();
		let answer: (outcome: PersonalOutcome) => void = () => {};
		command.mockImplementation(() => new Promise((resolve) => (answer = resolve)));
		query.mockResolvedValue(page([]));
		await write("B, please.");
		input().value = "And a test.";
		view?.dispose();
		answer(DONE);
		await settle();
		expect(left).toEqual({ text: "And a test." });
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

	it("joins no older page to messages that were read anew meanwhile", async () => {
		query.mockResolvedValue(page([message(2, "A or B?")], true));
		open();
		await settle();
		let older: (outcome: PersonalOutcome) => void = () => {};
		query.mockImplementation((each) =>
			each.read === "timeline" && each.range !== "latest"
				? new Promise((resolve) => (older = resolve))
				: Promise.resolve(page([message(90, "Much later.")], true)),
		);
		host.querySelector<HTMLButtonElement>(".agent-chat__older")!.click();
		view?.told();
		await settle();
		older(page([mine(1, "Fix it.")]));
		await settle();
		expect(words()).toEqual(["Much later."]);
		expect(host.querySelector<HTMLButtonElement>(".agent-chat__older")!.hidden).toBe(false);
	});

	it("shows a reply to one message in line, as it marks it read", async () => {
		query.mockResolvedValue(page([mine(1, "Fix it."), message(2, "Done.", { threadRoot: 1 })]));
		open();
		await settle();
		expect(words()).toEqual(["Fix it.", "Done."]);
		expect(sent("mark_read")).toHaveLength(1);
	});

	it("says how old the messages of a removed agent are, too", async () => {
		query.mockRejectedValue(new Error("no route"));
		open({
			row: { ...row, with: [{ ...row.with[0], here: false }] },
			kept: { readAtMs: AT, answer: { answer: "messages", with: { messages: [message(2, "Bye.")], more: false } } },
		});
		await settle();
		const lines = [...host.querySelectorAll(".chat__closed p")].map((each) => each.textContent);
		expect(lines).toHaveLength(2);
		expect(lines[0]).toBe(t("talk.gone", { agent: "login-fix" }));
		expect(lines[1]).toContain("Laptop");
	});

	it("names the files of a message, and takes no answer for an agent that is gone", async () => {
		query.mockResolvedValue(
			page([message(2, "Here.", { attachments: [{ id: "att-1", name: "report.pdf", mediaType: "application/pdf", bytes: 9 }] })]),
		);
		open({ row: { ...row, with: [{ ...row.with[0], here: false }] } });
		await settle();
		expect(host.querySelector(".chat__file-name")?.textContent).toBe("report.pdf");
		expect(host.querySelector("textarea")).toBeNull();
		expect(host.querySelector(".chat__closed")?.textContent).toBe(t("talk.gone", { agent: "login-fix" }));
	});
});
