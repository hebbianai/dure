import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { bytesToBase64 } from "@/lib/platform/base64";
import { sentAgainAs } from "@/lib/team/deliveryWait";
import type { TeamMessage, TeamRecentConversation } from "@/lib/team/teamModel";
import { createImageCache } from "./chatImages";
import { t } from "./i18n";
import { turnClock } from "./computerClock";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import type { PersonalCommand, PersonalOutcome, PersonalQuery, ReceivedFile } from "./personalCommands";
import type { Draft } from "./personalKept";
import { NEW_CARD_HOLD_MS } from "./requestPress";
import { createTalkCloud, type TalkCloudPort } from "./talkCloud";
import { createTalkView } from "./talkView";
import type { TalkController } from "./talkViewOptions";
import type { TalkViewOptions } from "./talkViewOptions";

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
const page = (messages: object[], more = false, receipts?: object[]): PersonalOutcome => ({
	result: { answer: { answer: "messages", with: { messages, more, receipts } } },
});
const DONE: PersonalOutcome = { result: { reply: { reply: "done" } } };

const settle = async () => {
	for (let turn = 0; turn < 40; turn += 1) await Promise.resolve();
};

describe("talkView", () => {
	const query = vi.fn<(query: PersonalQuery) => Promise<PersonalOutcome>>();
	const command = vi.fn<(command: PersonalCommand) => Promise<PersonalOutcome>>();
	const keep = vi.fn();
	const showFile = vi.fn<(file: ReceivedFile) => Promise<void>>();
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
			showFile,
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

	it("posts a message the person didn't type, and leaves the box as it is (#4429)", async () => {
		query.mockResolvedValue(page([message(1, "Fixed.")]));
		command.mockResolvedValue(DONE);
		open();
		await settle();
		input().value = "Half a thought";
		input().dispatchEvent(new Event("input"));
		// It stands there at once, before the computer lists it.
		query.mockReturnValue(new Promise(() => {}));
		expect(await view?.post("Push your changes.", "press-1")).toBeUndefined();
		await settle();
		expect(sent("post")).toEqual([{ do: "post", conversation: "cnv-1", body: "Push your changes.", clientId: "press-1" }]);
		expect(host.textContent).toContain("Push your changes.");
		expect(input().value).toBe("Half a thought");
		command.mockRejectedValueOnce(new Error("gone"));
		expect(await view?.post("Push your changes.", "press-2")).toMatchObject({ why: expect.any(String) });
		expect(input().value).toBe("Half a thought");
	});

	it("leaves the agent's line about its changes to the card that asks about them, while it stands (#4429)", async () => {
		const body = "Fixed.\n\nChanges not pushed.";
		query.mockResolvedValue(page([message(1, body), message(2, body)]));
		let asked = true;
		const offer = document.createElement("li");
		offer.dataset.cloudChanges = "";
		open({ asks: () => (asked ? offer : document.createElement("li")) });
		await settle();
		const lines = () => words().map((each) => each?.includes("Changes not pushed."));
		expect(lines()).toEqual([true, false]);
		asked = false;
		view?.asked();
		expect(lines()).toEqual([true, true]);
	});

	it.each([{ receipts: undefined }, { receipts: [{ seq: 1, status: "newer-state" }] }])("renders an old or newer receipt page: %j", async ({ receipts }) => {
		query.mockResolvedValue({ result: { answer: { answer: "messages", with: {
			messages: [mine(1, "My question")], more: false, ...(receipts ? { receipts } : {}),
		} } } });
		open();
		await settle();
		expect(words()).toContain("My question");
		expect(host.textContent).not.toContain(t("talk.receipt.saved"));
	});

	beforeEach(() => {
		names = 0;
		left = undefined;
		keep.mockReset();
		showFile.mockReset().mockResolvedValue(undefined);
		query.mockReset().mockResolvedValue(page([mine(1, "Fix it."), message(2, "A or B?")]));
		command.mockReset().mockResolvedValue(DONE);
		host = document.body.appendChild(document.createElement("div"));
	});

	describe("suggested replies", () => {
		beforeEach(() => vi.useFakeTimers());

		const choices = ["Keep both", "Use *only* the new one"];
		const offer = message(2, "Which way?\n1. Keep both\n2. Use *only* the new one", { choices });
		const group = () => host.querySelector<HTMLElement>(".talk__suggestions [role=group]");
		const buttons = () => [...host.querySelectorAll<HTMLButtonElement>(".talk__suggestions button")];
		const reason = () => host.querySelector(".talk__suggestions .talk-question__note")?.textContent;
		const send = () => host.querySelector<HTMLButtonElement>(".chat__send")!;
		const posts = () => command.mock.calls.map(([each]) => each).filter((each) => each.do === "post");
		const show = async (options: Partial<TalkViewOptions> = {}) => {
			query.mockResolvedValue(page([message(1, "Earlier"), offer]));
			open(options);
			await settle();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
		};

		it("holds new choices for half a second, including an edit of the same message", async () => {
			await show();
			query.mockResolvedValue(page([{ ...offer, choices: ["Yes", "No"] }]));
			view?.told();
			await settle();
			const [first, second] = buttons();
			first.click();
			expect(posts()).toEqual([]);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS - 1);
			expect([first.disabled, second.disabled]).toEqual([true, true]);
			view?.asked();
			vi.advanceTimersByTime(1);
			expect([first.disabled, second.disabled]).toEqual([false, false]);
			first.click();
			await settle();
			expect(posts()).toHaveLength(1);
			expect(posts()[0]).toMatchObject({ body: "Yes", answers: { seq: 2 } });
		});

		it.each([
			["an edit", { ...offer, choices: ["Yes", "No"] }],
			["a new message with the same choices", message(3, "Again?", { choices })],
		])("ignores a press that started before %s", async (_, next) => {
			await show();
			buttons()[0].dispatchEvent(new Event("pointerdown", { bubbles: true }));
			query.mockResolvedValue(page([next]));
			view?.told();
			await settle();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			const first = buttons()[0];
			expect(first.disabled).toBe(false);
			first.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
			expect(posts()).toEqual([]);
		});

		it("holds the same choices again after they leave and return", async () => {
			let allowed = true;
			await show({ unanswered: () => allowed ? undefined : {} });
			allowed = false;
			view?.asked();
			expect(group()).toBeNull();
			allowed = true;
			view?.asked();
			buttons()[0].click();
			expect(posts()).toEqual([]);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			buttons()[0].click();
			await settle();
			expect(posts()).toHaveLength(1);
		});

		it("offers the last agent message in order, keeping the list in the message", async () => {
			await show();
			expect(group()?.getAttribute("aria-label")).toBe("Suggested replies");
			expect(group()?.closest<HTMLElement>("[data-seq]")?.dataset.seq).toBe("2");
			expect(buttons().map((button) => button.textContent)).toEqual(choices);
			expect(host.querySelector(".talk-question")).toBeNull();
			expect(words()[1]).toContain("Keep both");
			expect(words()[1]).toContain("Use only the new one");
			query.mockResolvedValue(page([offer, message(3, "Done")]));
			view?.told();
			await settle();
			expect(group()).toBeNull();
		});

		it.each([
			["the person's message", mine(2, "Mine", { choices })],
			["a page behind the list", message(1, "Earlier", { choices })],
			["a deleted message", { ...offer, deletedAtMs: AT }],
			["a thread", { ...offer, threadRoot: 1 }],
		])("omits suggestions on %s", async (_, last) => {
			query.mockResolvedValue(page([last]));
			open();
			await settle();
			expect(group()).toBeNull();
		});

		it("does not revive an older message when its edit arrives last", async () => {
			const latest = message(3, "Never mind");
			query.mockResolvedValue(page([latest]));
			open();
			await settle();
			query.mockResolvedValue(page([latest, { ...offer, editedAtMs: AT + 10_000 }]));
			view?.told();
			await settle();
			expect(words()[0]).toContain("Which way?");
			expect(group()).toBeNull();
		});

		it("waits for the newest page after a search hit, even when the hit is last", async () => {
			await show({ match: 2 });
			expect(group()).toBeNull();
			host.querySelector<HTMLButtonElement>(".talk__latest")!.click();
			await settle();
			expect(buttons()).toHaveLength(2);
		});

		it("never offers the search page if the read to return to the end fails", async () => {
			query.mockResolvedValueOnce(page([offer], true)).mockRejectedValueOnce(new Error("offline"));
			open({ match: 2 });
			await settle();
			host.querySelector<HTMLButtonElement>(".talk__latest")!.click();
			await settle();
			expect(group()).toBeNull();
		});

		it("keeps an unconfirmed name when permission is being checked as the reply returns", async () => {
			let checking = false;
			await show({ unanswered: () => checking ? {} : undefined });
			command.mockResolvedValueOnce({ failed: "unavailable" });
			buttons()[0].click();
			checking = true;
			view?.asked();
			await settle();
			expect(group()).toBeNull();
			checking = false;
			view?.asked();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			buttons()[0].click();
			await settle();
			expect(posts().map(({ clientId }) => clientId)).toEqual(["answer-1", "answer-1"]);
		});

		it("keeps a newer offer independent of a slow reply to the previous one", async () => {
			await show();
			let finish!: (value: PersonalOutcome) => void;
			command.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
			buttons()[0].click();
			query.mockResolvedValue(page([offer, message(3, "Another?", { choices: ["Yes", "No"] })]));
			view?.told();
			await settle();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			expect(buttons().map((button) => button.disabled)).toEqual([true, true]);
			finish({ failed: "unknown" });
			await settle();
			expect(buttons().map((button) => button.textContent)).toEqual(["Yes", "No"]);
			expect(reason()).toBe("");
			buttons()[0].click();
			await settle();
			expect(posts()[1]).toMatchObject({ clientId: "answer-2", body: "Yes", answers: { seq: 3 } });
		});

		it("distinguishes older history from a delivery read that ends before the newest message", async () => {
			const waiting = mine(1, "Earlier", { notDelivered: [{ agent: AGENT, limit: "agent.step" }] });
			query.mockResolvedValue(page([waiting, offer], true));
			open();
			await settle();
			expect(buttons()).toHaveLength(2);
			await vi.advanceTimersByTimeAsync(6_000);
			expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ range: { after: 0 } }));
			expect(group()).toBeNull();
		});

		it("rechecks permission silently including at tap time", async () => {
			let unanswered: { why?: string } | undefined = {};
			await show({ unanswered: () => unanswered });
			expect(group()).toBeNull();
			unanswered = undefined;
			view?.asked();
			expect(buttons()).toHaveLength(2);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			unanswered = { why: "talk.question.server" };
			buttons()[0].click();
			view?.asked();
			expect(posts()).toEqual([]);
			expect(host.querySelector(".talk__suggestions")).toBeNull();
		});

		it("replaces denied suggestions with the reason until a newer message arrives, even across openings", async () => {
			const suggestions = {};
			await show({ suggestions });
			command.mockResolvedValueOnce({ failed: "phone_not_allowed" });
			buttons()[0].click();
			await settle();
			expect(group()).toBeNull();
			expect(reason()).toBe(t("answer.phoneNotAllowed"));
			expect(host.querySelector(".talk__suggestions")?.closest<HTMLElement>("[data-seq]")?.dataset.seq).toBe("2");
			expect(note().hidden).toBe(true);
			view!.dispose();
			host.replaceChildren();
			await show({ suggestions, unanswered: () => ({}) });
			expect(group()).toBeNull();
			expect(reason()).toBe(t("answer.phoneNotAllowed"));
			query.mockResolvedValue(page([offer, message(3, "Done")]));
			view?.told();
			await settle();
			expect(host.querySelector(".talk__suggestions")).toBeNull();
		});

		it("leaves the reason for a denied typed reply to the field", async () => {
			left = { text: "My reply", replyTo: 1 };
			await show();
			command.mockResolvedValueOnce({ failed: "phone_not_allowed" });
			await write("My reply");
			expect(note().textContent).toBe(t("talk.refused.replyNotAllowed", { computer: "Laptop" }));
			expect(host.querySelector(".talk__suggestions")).toBeNull();
		});

		it("shows no suggestions for an agent that no longer takes messages", async () => {
			await show({ row: { ...row, with: [{ ...row.with[0], here: false }] } });
			expect(group()).toBeNull();
		});

		it("does not offer a page with an unreadable newer message", async () => {
			query.mockResolvedValue({ result: { answer: { answer: "messages", with: { messages: [offer], missing: 3 } } } });
			open();
			await settle();
			expect(group()).toBeNull();
		});

		it("posts the exact choice once, blocking Send and leaving the field, quote, file and keyboard alone", async () => {
			const item = { id: "item-1", name: "plan.pdf", file: new Blob(["plan"]) };
			left = { text: "Half a thought", items: [item], replyTo: 1 };
			await show();
			const draft = left;
			const field = input();
			field.focus();
			field.setSelectionRange(2, 5);
			let finish!: (value: PersonalOutcome) => void;
			command.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
			const [one, two] = buttons();
			expect(two.dispatchEvent(new Event("pointerdown", { bubbles: true, cancelable: true }))).toBe(false);
			two.click();
			expect(buttons().map((button) => button.disabled)).toEqual([true, true]);
			expect(send().disabled).toBe(true);
			one.click();
			send().click();
			expect(posts()).toEqual([{
				do: "post", conversation: "cnv-1", clientId: "answer-1", body: choices[1], answers: { seq: 2 }, readThrough: 2,
			}]);
			const pending = view!.sent();
			expect(pending).toBeDefined();
			view?.setVisible(false);
			view?.setVisible(true);
			await settle();
			expect(buttons()[1].disabled).toBe(true);
			query.mockReturnValue(new Promise(() => {}));
			finish(DONE);
			await pending;
			expect(group()).toBeNull();
			expect(send().disabled).toBe(false);
			expect(left).toEqual(draft);
			expect(field.value).toBe("Half a thought");
			expect(host.querySelector(".chat__picture-name")?.textContent).toBe("plan.pdf");
			expect(host.querySelector(".talk__reply-bar-quote")?.textContent).toContain("Earlier");
			expect(document.activeElement).toBe(field);
			expect([field.selectionStart, field.selectionEnd]).toEqual([2, 5]);
			expect(host.querySelector(".chat__outgoing .chat__quote")?.textContent).toContain("Which way?");
		});

		it("hides the offer during a typed send and while its fate is unknown", async () => {
			await show();
			const old = buttons()[0];
			let finish!: (value: PersonalOutcome) => void;
			command.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
			await write("Something else");
			expect(group()).toBeNull();
			old.click();
			expect(posts()).toHaveLength(1);
			finish({ failed: "unavailable" });
			await settle();
			expect(group()).toBeNull();
			expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));
		});

		it("restores the offer on a typed refusal but never after success on a lagging page", async () => {
			await show();
			command.mockResolvedValueOnce({ failed: "invalid_request" });
			await write("Other words");
			expect(buttons()).toHaveLength(2);
			await write("Other words");
			expect(group()).toBeNull();
			query.mockResolvedValue(page([offer, message(4, "Next?", { choices })]));
			view?.told();
			await settle();
			expect(group()?.closest<HTMLElement>("[data-seq]")?.dataset.seq).toBe("4");
		});

		it("keeps keyboard focus and gives the question's reason without holding the buttons again", async () => {
			await show();
			command.mockResolvedValueOnce({ failed: "invalid_request" });
			const first = buttons()[0];
			first.focus();
			first.click();
			expect((document.activeElement as HTMLElement).dataset.seq).toBe("2");
			await settle();
			expect(buttons()[0]).toBe(first);
			expect(first.disabled).toBe(false);
			expect(document.activeElement).toBe(first);
			expect(reason()).toBe(t("talk.question.update", { computer: "Laptop" }));
			expect(note().hidden).toBe(true);
			buttons()[1].focus();
			buttons()[1].click();
			await settle();
			expect(group()).toBeNull();
			expect((document.activeElement as HTMLElement).closest("[data-seq]")?.getAttribute("data-seq")).toBe("2");
		});

		it("leaves focus alone after a touch, including when the answer is refused", async () => {
			await show();
			command.mockResolvedValueOnce({ failed: "agent_unknown" });
			const button = buttons()[0];
			button.dispatchEvent(new Event("pointerdown", { bubbles: true, cancelable: true }));
			button.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
			expect(document.activeElement).toBe(document.body);
			await settle();
			expect(reason()).toBe(t("talk.question.other", { computer: "Laptop" }));
			expect(document.activeElement).toBe(document.body);
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			expect(document.activeElement).toBe(document.body);
		});

		it("reuses an unconfirmed choice's name across openings and remembers success", async () => {
			const suggestions = {};
			const reopen = async () => {
				view!.dispose();
				host.replaceChildren();
				await show({ suggestions });
			};
			await show({ suggestions });
			command.mockResolvedValueOnce({ failed: "unknown" });
			buttons()[0].click();
			await settle();
			expect(reason()).toBe(t("talk.question.unconfirmed", { computer: "Laptop" }));
			await reopen();
			buttons()[0].click();
			await settle();
			expect(posts().map(({ clientId }) => clientId)).toEqual(["answer-1", "answer-1"]);
			await reopen();
			expect(group()).toBeNull();
		});

		it("checks another choice against the latest page and stops when the first arrived", async () => {
			await show();
			command.mockResolvedValueOnce({ failed: "unavailable" });
			buttons()[0].click();
			await settle();
			query.mockRejectedValueOnce(new Error("offline"));
			buttons()[1].click();
			await settle();
			expect(posts()).toHaveLength(1);
			expect(host.querySelector(".chat__hint")?.textContent).toContain("Laptop");
			expect(reason()).toBe(t("talk.question.unreachable", { computer: "Laptop" }));
			query.mockResolvedValue(page([offer, mine(3, choices[0], { clientId: "answer-1" })]));
			buttons()[1].click();
			await settle();
			expect(posts()).toHaveLength(1);
			expect(group()).toBeNull();
		});

		it("sends another choice under a new name only after checking the first did not arrive", async () => {
			await show();
			command.mockResolvedValueOnce({ failed: "unknown" });
			buttons()[0].click();
			await settle();
			let finish!: (value: PersonalOutcome) => void;
			query.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
			buttons()[1].click();
			await settle();
			expect(posts()).toHaveLength(1);
			finish(page([offer]));
			await settle();
			expect(posts().map(({ body, clientId }) => [body, clientId])).toEqual([
				[choices[0], "answer-1"], [choices[1], "answer-2"],
			]);
			expect(group()).toBeNull();
		});
	});

	describe("newer versions of what the agent sent", () => {
		const first = message(2, "A first draft.", { replacedBy: 3 });
		const second = message(3, "Wider columns.", { replaces: { first: 2 } });
		const fold = () => host.querySelector<HTMLDetailsElement>(".talk__versions");
		const toggle = async (shown: boolean) => {
			fold()!.open = shown;
			fold()!.dispatchEvent(new Event("toggle"));
			await settle();
		};

		it("folds the earlier one under the newest, and opens on its time and words", async () => {
			query.mockResolvedValue(page([mine(1, "Send it."), first, second]));
			open();
			await settle();
			const rows = [...host.querySelectorAll<HTMLElement>(".chat__messages > .chat__row")];
			expect(rows.map((each) => each.dataset.seq)).toEqual(["1", "3"]);
			expect(fold()?.open).toBe(false);
			expect(fold()?.querySelector("summary")?.textContent).toContain(t("talk.versions.one"));
			expect(fold()?.querySelector(".talk__version")).toBeNull();
			await toggle(true);
			expect(fold()?.querySelector(".talk__version")?.textContent).toContain("A first draft.");
			expect(fold()?.querySelector("time")?.dateTime).toBe(new Date(AT + 2_000).toISOString());
			// Drawn again for a newer one, it stays open.
			query.mockResolvedValue(page([mine(1, "Send it."), first, { ...second, replacedBy: 4 }, message(4, "Yearly prices.", { replaces: { first: 2 } })]));
			view?.told();
			await settle();
			expect(fold()?.open).toBe(true);
			expect(fold()?.querySelector("summary")?.textContent).toContain(t("talk.versions", { count: 2 }));
		});

		it("keeps one the person answered in its place, with the way to the newest", async () => {
			const scrolled = vi.fn();
			HTMLElement.prototype.scrollIntoView = scrolled;
			query.mockResolvedValue(page([{ ...first, seq: 1, id: "m-1", replacedBy: 3 }, mine(2, "Wider, please."), { ...second, replaces: { first: 1 } }]));
			open();
			await settle();
			expect(fold()).toBeNull();
			const newer = host.querySelector<HTMLButtonElement>(".talk__newer")!;
			expect(newer.closest<HTMLElement>(".chat__row")?.dataset.seq).toBe("1");
			expect(newer.textContent).toBe(t("talk.versions.newer"));
			newer.click();
			expect(scrolled.mock.contexts.map((each) => (each as HTMLElement).dataset.seq)).toEqual(["3"]);
			expect((document.activeElement as HTMLElement).dataset.seq).toBe("3");
		});

		it("reads the ones before the first message held as it opens, once when that fails", async () => {
			const newest = page([message(9, "Wider columns.", { replaces: { first: 2 } })], true);
			query.mockResolvedValueOnce(newest).mockRejectedValueOnce(new Error("away"));
			open();
			await settle();
			expect(fold()?.querySelector("summary")?.textContent).toContain(t("talk.versions.some"));
			await toggle(true);
			expect(query).toHaveBeenCalledTimes(2);
			expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ range: { before: 9 } }));
			expect(fold()?.textContent).toContain(t("talk.unreachable", { computer: "Laptop" }));
			// Drawn again open, it tells so, and asks no more by itself.
			await toggle(true);
			expect(query).toHaveBeenCalledTimes(2);
			// Opened again, it says that it reads, and keeps the focus on its line.
			let arrive = (_: PersonalOutcome) => {};
			query.mockReturnValueOnce(new Promise((resolve) => { arrive = resolve; }));
			await toggle(false);
			fold()!.querySelector("summary")!.tabIndex = 0;
			fold()!.querySelector("summary")!.focus();
			await toggle(true);
			expect(fold()?.textContent).toContain(t("chat.loading"));
			arrive(page([mine(1, "Send it."), { ...first, replacedBy: 9 }]));
			await settle();
			expect(query).toHaveBeenCalledTimes(3);
			expect(fold()?.open).toBe(true);
			expect(fold()?.querySelector("summary")?.textContent).toContain(t("talk.versions.one"));
			expect(fold()?.textContent).toContain("A first draft.");
		});

		it("reads on by itself once the computer answers again, and not while the person is elsewhere", async () => {
			const newest = page([message(9, "Wider columns.", { replaces: { first: 2 } })], true);
			query.mockResolvedValueOnce(newest).mockRejectedValueOnce(new Error("away"));
			open();
			await settle();
			await toggle(true);
			view?.setVisible(false);
			query.mockResolvedValueOnce(newest);
			view?.told();
			await settle();
			expect(query).toHaveBeenCalledTimes(2);
			query.mockResolvedValueOnce(page([mine(1, "Send it."), { ...first, replacedBy: 9 }]));
			view?.setVisible(true);
			await settle();
			expect(query).toHaveBeenCalledTimes(4);
			expect(fold()?.textContent).toContain("A first draft.");
		});

		it("asks for them only where the computer says them, and again once it does", async () => {
			let reads: readonly string[] | undefined;
			open({ reads: () => reads });
			await settle();
			expect(query.mock.calls[0]?.[0]).not.toHaveProperty("reads");
			reads = ["messages.replace.v1"];
			view?.listed();
			await settle();
			expect(query).toHaveBeenCalledTimes(2);
			expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ reads }));
			view?.asked();
			await settle();
			expect(query).toHaveBeenCalledTimes(2);
		});
	});

	it("shows one receipt for the answered messages and only the wait for the queued one", async () => {
		query.mockResolvedValue({
			result: {
				answer: {
					answer: "messages",
					with: {
						messages: [
							mine(1, "First line"),
							mine(2, "Second line"),
							mine(3, "One more", {
								notDelivered: [{ agent: AGENT, limit: "agent.step" }],
							}),
						],
						more: false,
						receipts: [
							{ seq: 1, status: "answered" },
							{ seq: 2, status: "answered" },
							{ seq: 3, status: "sent" },
						],
					},
				},
			},
		});
		open();
		await settle();
		const captions = [...host.querySelectorAll(".chat__meta-text > span")].map(
			(each) => each.textContent,
		);
		expect(
			captions.filter((text) =>
				text?.startsWith(`${t("talk.receipt.answered")} · `),
			),
		).toHaveLength(1);
		expect(
			captions.some((text) => text?.startsWith(`${t("talk.receipt.saved")} · `)),
		).toBe(false);
		expect(
			captions.some(
				(text) =>
					text?.includes(t("talk.delivery.step", { agent: "login-fix" })) &&
					!text.includes(t("talk.receipt.saved")),
			),
		).toBe(true);
	});
	it("says which account Dure chose under the message that started the agent, and nowhere else", async () => {
		query.mockResolvedValue(page([mine(1, "Fix it."), message(2, "On it."), mine(3, "Thanks.")]));
		const first = { reason: "first", leftPercent: 43, name: "Home" };
		for (const [notice, line] of [
			[{ ...first, resetsAtMs: AT + 60_000 + 21.5 * 3_600_000 }, "Dure chose the account “Home”: 43% left this week, resets in 21 hr."],
			[first, "Dure chose the account “Home”: 43% left this week."],
			[{ ...first, resetsAtMs: AT }, "Dure chose the account “Home”."],
			// A repeated start and one moved at a limit have no numbers of the chosen account.
			[{ reason: "planned", name: "Home" }, "Dure chose the account “Home”."],
		] as const) {
			open({ launch: { seq: 1, notice } });
			await settle();
			// Dure says it, so it stands apart from the person's words.
			const said = [...host.querySelectorAll(".talk__line")].filter((each) => each.textContent === line);
			expect(said).toHaveLength(1);
			expect(said[0].previousElementSibling?.textContent).toContain("Fix it.");
			view?.dispose();
			host.replaceChildren();
		}
	});
	it("keeps the preceding message's receipt when the last message is waiting", async () => {
		query.mockResolvedValue(page([
			mine(1, "First"),
			mine(2, "Next", { notDelivered: [{ agent: AGENT, limit: "agent.step" }] }),
		], false, [{ seq: 1, status: "sent" }, { seq: 2, status: "sent" }]));
		open();
		await settle();
		const rows = host.querySelectorAll(".chat__messages .chat__row");
		expect(rows[0].textContent).toContain(t("talk.receipt.saved"));
		expect(rows[1].textContent).not.toContain(t("talk.receipt.saved"));
	});

	afterEach(() => {
		view?.dispose();
		host.remove();
		vi.useRealTimers();
	});

	describe("the way to a waiting message's terminal", () => {
		const held = (seq: number, limit = "delivery.waiting", agent = AGENT) =>
			mine(seq, `Message ${seq}`, { notDelivered: [{ agent, limit }] });
		const button = () => host.querySelector<HTMLButtonElement>(".chat__meta .talk__terminal");
		const waiting = () => t("talk.delivery.other", { agent: "login-fix" });

		it.each(["listing", "read"])("keeps the waiting row and later rows when the %s fails and recovers", async (change) => {
			let reachable = true;
			query.mockResolvedValue(page([held(1), message(2, "Keep this selection"), mine(3, "And this row")]));
			open({ terminal: () => reachable ? vi.fn() : undefined });
			await settle();
			const rows = () => [...host.querySelectorAll(".chat__row")];
			const before = rows();
			expect(before).toHaveLength(3);
			expect(button()).not.toBeNull();
			for (const available of [false, true]) {
				if (change === "listing") {
					reachable = available;
					view?.listed();
				} else {
					if (!available) query.mockRejectedValueOnce(new Error("offline"));
					view?.told();
					await settle();
				}
				expect(!!button()).toBe(available);
				const after = rows();
				for (const [index, row] of before.entries()) expect(after[index]).toBe(row);
			}
		});

		it("offers only the newest wait for this agent, even beside other holds with the same words", async () => {
			query.mockResolvedValue(page([
				held(1), held(2), held(3, "agent.step"), held(4, "agent.approval"), held(5, "agent.question"),
				held(6, "delivery.unconfirmed"), held(7, "agent.future"), held(8, "delivery.waiting", "another"),
			]));
			const openTerminal = vi.fn();
			open({ terminal: () => openTerminal });
			await settle();
			const rows = [...host.querySelectorAll(".chat__row")];
			expect(rows[0].textContent).toContain(waiting());
			expect(rows[1].textContent).toContain(waiting());
			expect(host.querySelectorAll(".talk__terminal")).toHaveLength(1);
			expect([...host.querySelectorAll(".talk__again")].map((each) => each.closest(".chat__row"))).toEqual([rows[5]]);
			expect(rows[1].querySelector(".talk__terminal")).toBe(button());
			expect(button()?.textContent).toBe(t("chat.openTerminal"));
			button()?.click();
			expect(openTerminal).toHaveBeenCalledOnce();
		});

		it("moves the button to the remaining wait and clears it with the sentence when taken", async () => {
			vi.useFakeTimers();
			const openTerminal = vi.fn();
			query.mockResolvedValue(page([held(1), held(2)]));
			open({ terminal: () => openTerminal });
			await settle();
			expect(button()?.closest(".chat__row")?.textContent).toContain("Message 2");
			const previous = button()!;
			query.mockResolvedValue(page([held(1), mine(2, "Message 2")]));
			await vi.advanceTimersByTimeAsync(6_000);
			expect(button()?.closest(".chat__row")?.textContent).toContain("Message 1");
			previous.click();
			expect(openTerminal).not.toHaveBeenCalled();
			query.mockResolvedValue(page([mine(1, "Message 1"), mine(2, "Message 2")]));
			view?.told();
			await settle();
			expect(host.textContent).not.toContain(waiting());
			expect(button()).toBeNull();
		});

		it("keeps only the words while the conversation cannot be reached", async () => {
			query.mockResolvedValue(page([held(1)]));
			open({ terminal: () => vi.fn() });
			await settle();
			expect(button()).not.toBeNull();
			query.mockRejectedValueOnce(new Error("offline"));
			view?.told();
			await settle();
			expect(host.textContent).toContain(waiting());
			expect(button()).toBeNull();
			view?.told();
			await settle();
			expect(button()).not.toBeNull();
		});

		it("never offers a terminal for a removed agent even with a session still listed", async () => {
			query.mockResolvedValue(page([held(1)]));
			open({ row: { ...row, with: [{ ...row.with[0], here: false }] }, terminal: () => vi.fn() });
			await settle();
			expect(host.textContent).toContain(waiting());
			expect(button()).toBeNull();
		});
	});

	it.each([
		["agent.step", "talk.delivery.step"],
		["delivery.waiting", "talk.delivery.other"],
		["delivery.unconfirmed", "talk.delivery.unconfirmed"],
	] as const)("clears %s between watch notices and stops rereading", async (limit, key) => {
		vi.useFakeTimers();
		query.mockResolvedValueOnce(page([mine(1, "While you work", {
			notDelivered: [{ agent: AGENT, limit }],
		})]));
		open();
		await settle();
		const wait = t(key, { agent: "login-fix" });
		expect(host.textContent).toContain(wait);
		expect(host.textContent).not.toContain(t("talk.receipt.saved"));
		query.mockResolvedValue(page([mine(1, "While you work")]));
		await vi.advanceTimersByTimeAsync(6_000);
		expect(query).toHaveBeenCalledTimes(2);
		expect(host.textContent).not.toContain(wait);
		expect(host.textContent).not.toContain(t("talk.receipt.saved"));
		await vi.advanceTimersByTimeAsync(60_000);
		expect(query).toHaveBeenCalledTimes(2);
	});

	it("changes just a pending step caption during compaction", async () => {
		query.mockResolvedValueOnce(page([mine(1, "While you work", {
			notDelivered: [{ agent: AGENT, limit: "agent.step" }],
		})]));
		open();
		await settle();
		view?.agentWorks({ compactingSinceMs: AT });
		expect(host.textContent).toContain("login-fix reads it once it has compacted.");
		view?.agentWorks(true);
		expect(host.textContent).toContain("Delivery pending · login-fix is working");
	});

	it("keeps following the original message from a hold through a confirmed answer", async () => {
		vi.useFakeTimers();
		const current = (status: string, limit?: string, inSession?: boolean) => page(
			[mine(1, "While you work", limit ? { notDelivered: [{ agent: AGENT, limit }] } : {})],
			false, [{ seq: 1, status, inSession }],
		);
		query.mockResolvedValueOnce(current("sent", "agent.step", true))
			.mockResolvedValueOnce(current("sent"))
			.mockResolvedValueOnce(current("sent", undefined, true))
			.mockResolvedValueOnce(page([mine(1, "While you work")]))
			.mockResolvedValueOnce(current("read"))
			.mockResolvedValue(current("answered"));
		open();
		await settle();
		expect(host.textContent).not.toContain(t("talk.receipt.saved"));
		for (const status of ["saved", "inSession", "inSession", "read", "answered"] as const) {
			await vi.advanceTimersByTimeAsync(6_000);
			expect(host.textContent).toContain(t(`talk.receipt.${status}`));
			expect(words()).toEqual(["While you work"]);
		}
		await vi.advanceTimersByTimeAsync(60_000);
		expect(query).toHaveBeenCalledTimes(6);
		expect(command).not.toHaveBeenCalled();
	});

	it("rereads the loaded page whose wait moved outside the latest page", async () => {
		vi.useFakeTimers();
		query.mockResolvedValueOnce(page([mine(1, "While you work", {
			notDelivered: [{ agent: AGENT, limit: "agent.step" }],
		}), message(2, "Still working")], true));
		open();
		await settle();
		query.mockResolvedValueOnce(page([message(2, "Still working"), message(3, "More work")], true));
		view?.told();
		await settle();
		expect(host.textContent).toContain(t("talk.delivery.step", { agent: "login-fix" }));
		query.mockResolvedValueOnce(page([mine(1, "While you work"), message(2, "Still working")], true));
		await vi.advanceTimersByTimeAsync(6_000);
		expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ range: { after: 0 } }));
		expect(host.textContent).not.toContain(t("talk.delivery.step", { agent: "login-fix" }));
		expect(words()).toEqual(["While you work", "Still working", "More work"]);
		await vi.advanceTimersByTimeAsync(60_000);
		expect(query).toHaveBeenCalledTimes(3);
	});

	it("shows a message's picture in place, and any other file as the chip that opens it", async () => {
		const shot = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2]);
		const plan = Uint8Array.from([0x25, 0x50, 0x44, 0x46, 3]);
		const attached = (id: string, name: string, mediaType: string, bytes: Uint8Array) => ({
			id,
			name,
			mediaType,
			bytes: bytes.length,
			sha256: createHash("sha256").update(bytes).digest("hex"),
		});
		const kept = new Map([
			["att-1", { file: attached("att-1", "shot.png", "image/png", shot), bytes: shot }],
			["att-2", { file: attached("att-2", "plan.pdf", "application/pdf", plan), bytes: plan }],
		]);
		const attachments = [...kept.values()].map(({ file }) => file);
		query.mockImplementation(async (asked) => {
			if (asked.read !== "file") return page([message(2, "Here.", { attachments })]);
			const { file, bytes } = kept.get(asked.attachment)!;
			return { result: { file, data: bytesToBase64(bytes), more: false } };
		});
		const asked = () => query.mock.calls.flatMap(([each]) => (each.read === "file" ? [each.attachment] : []));
		const pictures = createImageCache();
		const picture = () => host.querySelector<HTMLImageElement>(".chat__image-picture");
		open({ pictures });
		await vi.waitFor(() => expect(picture()?.src).toBe(`data:image/png;base64,${bytesToBase64(shot)}`));
		// The picture came by itself. The other file waits for a tap.
		expect(asked()).toEqual(["att-1"]);
		// The agent's words say what its files are.
		const bubble = host.querySelector(".chat__messages .chat__bubble")!;
		expect([...bubble.children].map((each) => each.className)).toEqual(["chat__p", "chat__images", "chat__files"]);
		const chip = host.querySelector<HTMLButtonElement>(".chat__file--opens")!;
		expect(chip.textContent).toBe("plan.pdfPDF · 5B");
		chip.click();
		await vi.waitFor(() => expect(showFile).toHaveBeenCalledTimes(1));
		expect(showFile).toHaveBeenCalledWith({
			name: "plan.pdf",
			mediaType: "application/pdf",
			dataB64: bytesToBase64(plan),
		});

		// Opened again, the conversation draws what was seen without asking.
		view?.dispose();
		host.replaceChildren();
		open({ pictures });
		await settle();
		expect(picture()?.alt).toBe("shot.png");
		expect(asked()).toEqual(["att-1", "att-2"]);
	});

	it("takes no file on a server's conversation", async () => {
		open();
		await settle();
		expect(host.querySelectorAll(".chat__attach")).toHaveLength(1);
		view?.dispose();
		host.replaceChildren();
		open({ files: false });
		await settle();
		expect(host.querySelectorAll(".chat__attach")).toHaveLength(0);
	});

	it("puts a file between the text and the question, right above its choices", async () => {
		const attachments = [{ id: "a.md", name: "a.md", mediaType: "text/plain", bytes: 2, sha256: "00" }];
		const ask: TeamMessage["ask"] = { response: { kind: "select", minSelections: 1, maxSelections: 1, options: [{ id: "1", label: "The chart" }, { id: "2", label: "A table" }] }, state: "open" };
		query.mockResolvedValue(page([message(2, "It is ready.\n\nWhich one?", { attachments, ask })]));
		open();
		await settle();
		const row = host.querySelector(".chat__messages .chat__row")!;
		expect([...row.querySelectorAll(".chat__p, .chat__files, button:not(.chat__file):not(.talk__action)")].map((each) => each.textContent)).toEqual([
			"It is ready.", expect.stringContaining("a.md"), "Which one?", "The chart", "A table",
		]);
	});

	it("gives each file a row of its own, however short its name is", async () => {
		const styles = document.head.appendChild(document.createElement("style"));
		styles.textContent = ["chatView.css", "talkView.css"]
			.map((name) => readFileSync(join(import.meta.dirname, name), "utf8"))
			.join("\n");
		const attachments = ["a.md", "b.md"].map((name) => ({ id: name, name, mediaType: "text/plain", bytes: 2, sha256: "00" }));
		query.mockResolvedValue(page([message(2, "Here.", { attachments })]));
		open();
		await settle();
		const files = host.querySelector(".chat__messages .chat__files")!;
		expect(files.children).toHaveLength(2);
		const { display, flexDirection, alignItems } = getComputedStyle(files);
		expect({ display, flexDirection, alignItems }).toEqual({ display: "flex", flexDirection: "column", alignItems: "flex-start" });
		styles.remove();
	});

	it("shows a missing Work match in place of live status until the person returns to the latest messages", async () => {
		query.mockResolvedValue(page([message(73, "After")]));
		open({ match: 72 });
		await settle();
		const status = () => host.querySelector(".chat__status")?.textContent;
		expect(status()).toBe(t("talk.match.missing"));
		view!.agentWorks({ workingSinceMs: AT - 60_000 });
		expect(status()).toBe(t("talk.match.missing"));
		query.mockResolvedValue(page([message(72, "Target"), message(73, "After")]));
		view!.told();
		await settle();
		expect(status()).toBe("");
		expect(host.querySelector(".talk__match")?.getAttribute("data-seq")).toBe("72");
		view!.agentWorks(true);
		expect(status()).toBe("");
		host.querySelector<HTMLButtonElement>(".talk__latest")!.click();
		await settle();
		expect(status()).toBe(t("chat.status.working"));
	});

	it("holds a Work match across a watch update without marking later messages read or caching a partial page", async () => {
		query.mockResolvedValue(page([message(71, "Before"), message(72, "Target"), message(73, "After")], true));
		open({ match: 72 });
		await settle();
		expect(query).toHaveBeenCalledWith(expect.objectContaining({ read: "timeline", range: { after: 61 } }));
		expect(words()).toEqual(["Before", "Target", "After"]);
		expect(host.querySelector(".talk__match")?.getAttribute("data-seq")).toBe("72");
		view!.told();
		await settle();
		expect(words()).toContain("Target");
		expect(command).not.toHaveBeenCalled();
		expect(keep).not.toHaveBeenCalled();
		query.mockResolvedValue(page([message(150, "Current")], true));
		host.querySelector<HTMLButtonElement>(".talk__latest")!.click();
		await settle();
		expect(words()).toEqual(["Current"]);
		expect(sent("mark_read")).toEqual([{ do: "mark_read", conversation: "cnv-1", seq: 150 }]);
	});

	it("leaves an older Work match and reads the latest page when accepting a cloud card", async () => {
		vi.useFakeTimers();
		localStorage.clear();
		const cloud = createTalkCloud({
			agent: () => ({
				provider: "codex",
				displayState: "waiting",
				activityAt: 1,
				row: {
					source: {
						kind: "hub",
						hubId: "hub",
						reachable: true,
						session: { agent_chat: true, box_id: "box", session_id: "agent-login", terminal_epoch: "epoch" },
					},
				},
			}) as unknown as ReturnType<TalkCloudPort["agent"]>,
			read: vi.fn(async () => ({
				outcome: "timeline" as const,
				timeline: {
					provider_id: "codex" as const,
					items: [{ kind: "cloud_changes" as const, sequence: 4, place: "waiting" as const, branch: "codex/dure-1", seen_by: "public" as const }],
					history_complete: true,
					latest: 9,
					turn: null,
					pending: [],
					queued: [],
				},
			})),
			post: (body, clientId) => view!.post(body, clientId),
			changed: () => view?.asked(),
			storage: localStorage,
		});
		try {
			query.mockResolvedValueOnce(page([message(71, "Before"), message(72, "Target")], true));
			open({ match: 72, asks: () => cloud.card() });
			await settle();
			expect(host.querySelector(".talk__latest")).not.toBeNull();
			expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ read: "timeline", range: { after: 61 } }));

			cloud.follow(true);
			await vi.advanceTimersByTimeAsync(0);
			await vi.advanceTimersByTimeAsync(NEW_CARD_HOLD_MS);

			const bring = [...host.querySelectorAll<HTMLButtonElement>(".talk-ask button")]
				.find((each) => each.textContent === t("chat.cloudChanges.bring"));
			expect(bring).toBeDefined();

			const cloudBody = t("chat.cloudChanges.message", { branch: "codex/dure-1" });
			query.mockResolvedValueOnce(page([mine(150, cloudBody), message(151, "Pushed to main.")], true));
			bring!.click();
			await settle();

			expect(sent("post")).toEqual([
				expect.objectContaining({ do: "post", conversation: "cnv-1", body: cloudBody }),
			]);
			expect(host.querySelector(".talk__latest")).toBeNull();
			expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ read: "timeline", range: "latest" }));
			expect(words()).toEqual([cloudBody, "Pushed to main."]);
			expect(host.querySelector(".chat__outgoing")?.children).toHaveLength(0);
		} finally {
			cloud.dispose();
			localStorage.clear();
		}
	});

	it("leaves an older Work match and reads the latest page when pressing Send again", async () => {
		const missed = mine(72, "Please check the build", {
			clientId: "first",
			notDelivered: [{ agent: AGENT, limit: "delivery.write_failed" }],
		});
		const resentId = sentAgainAs(missed as TeamMessage, AGENT);
		query.mockResolvedValueOnce(page([message(71, "Before"), missed], true));
		open({ match: 72 });
		await settle();
		expect(host.querySelector(".talk__latest")).not.toBeNull();
		expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ read: "timeline", range: { after: 61 } }));

		query.mockResolvedValueOnce(
			page([mine(150, "Please check the build", { clientId: resentId }), message(151, "Build is green.")], true),
		);
		host.querySelector<HTMLButtonElement>(".talk__again")!.click();
		await settle();

		expect(sent("post")).toEqual([
			{ do: "post", conversation: "cnv-1", body: "Please check the build", clientId: resentId },
		]);
		expect(host.querySelector(".talk__latest")).toBeNull();
		expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ read: "timeline", range: "latest" }));
		expect(words()).toEqual(["Please check the build", "Build is green."]);
		expect(host.querySelector(".chat__outgoing")?.children).toHaveLength(0);
	});

	it("stays on an older Work match when answering a question card", async () => {
		const asked = message(72, "Which option?", {
			ask: {
				state: "open",
				response: {
					kind: "select",
					minSelections: 1,
					maxSelections: 1,
					options: [{ id: "a", label: "Option A" }],
				},
			},
		});
		query.mockResolvedValue(page([message(71, "Before"), asked], true));
		open({ match: 72 });
		await settle();
		expect(host.querySelector(".talk__latest")).not.toBeNull();

		host.querySelector<HTMLButtonElement>(".talk-question__option")!.click();
		await settle();

		expect(sent("post")).toEqual([
			{
				do: "post",
				conversation: "cnv-1",
				body: "",
				clientId: "answer-1",
				answers: { seq: 72, value: { kind: "select", optionIds: ["a"] } },
			},
		]);
		expect(host.querySelector(".talk__latest")).not.toBeNull();
		expect(query).toHaveBeenLastCalledWith(expect.objectContaining({ read: "timeline", range: { after: 61 } }));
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

	it("says its agent works under the last message, and not of a computer that can't be reached", async () => {
		open();
		await settle();
		const status = () => host.querySelector<HTMLElement>(".chat__status")!;
		expect(status().hidden).toBe(true);

		view?.agentWorks(true);
		expect(status().hidden).toBe(false);
		expect(status().textContent).toBe(t("chat.status.working"));
		view?.agentWorks(false);
		expect(status().hidden).toBe(true);

		view?.agentWorks(true);
		query.mockRejectedValue(new Error("no route"));
		view?.told();
		await settle();
		// What it read stays; nothing is said of now.
		expect(words()).toEqual(["Fix it.", "A or B?"]);
		expect(status().hidden).toBe(true);
	});

	it.each([
		[-60_000, "Working"], [59_999, "Working"], [60_000, "Working · 1 min"],
		[599_000, "Working · 9 min"], [3_600_000, "Working · 1 hr"], [3_900_000, "Working · 1 hr 5 min"],
	] as const)("uses Work's whole minutes at %i ms", async (elapsed, expected) => {
		open();
		await settle();
		view?.agentWorks({ workingSinceMs: AT + 60_000 - elapsed, turnClock: turnClock(AT + 60_000, () => AT) });
		expect(host.querySelector(".chat__status")?.textContent).toBe(expected);
	});

	it("switches to the compaction clock and back in one turn", async () => {
		open();
		await settle();
		const turn = { workingSinceMs: AT - 600_000, turnClock: turnClock(AT, () => AT) };
		view?.agentWorks(turn);
		view?.agentWorks({ ...turn, compactingSinceMs: AT - 120_000 });
		expect(host.querySelector(".chat__status")?.textContent).toBe("Compacting its conversation · 2 min");
		view?.agentWorks(turn);
		expect(host.querySelector(".chat__status")?.textContent).toBe("Working · 10 min");
	});

	it.each([
		["en", "No output · 1 hr 23 min", "Open its terminal to check.", "Check it on the computer."],
		["ko", "출력 없음 · 1시간 23분", "터미널을 열어 확인하세요.", "컴퓨터에서 확인하세요."],
	] as const)("explains no output in %s with only the check this phone can make", async (language, line, terminal, computer) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		try {
			let opens = true;
			open({ terminal: () => opens ? vi.fn() : undefined });
			await settle();
			const turn = { quietSinceMs: AT - 83 * 60_000, turnClock: turnClock(AT), programReport: "Running tests" };
			view?.agentWorks(turn);
			const status = host.querySelector(".chat__status")!;
			expect(status.querySelector(".working-turn--quiet")?.textContent).toBe(line);
			expect(status.querySelector(".dure-loader, .talk__report, button")).toBeNull();
			expect(status.textContent).not.toContain("Running tests");
			const description = status.querySelector(".working-turn__description");
			expect(description?.textContent).toMatch(language === "en" ? /^The agent's turn has shown no output/ : /^이 시간 동안 에이전트의 작업에 출력이 없고/);
			expect(description?.textContent?.endsWith(terminal)).toBe(true);
			opens = false;
			view?.listed();
			expect(status.textContent?.endsWith(computer)).toBe(true);
			expect(status.textContent).not.toContain(terminal);
			view?.agentWorks({ ...turn, quietSinceMs: undefined });
			expect(status.querySelector(".working-turn__description")).toBeNull();
			expect(status.querySelector(".dure-loader")).not.toBeNull();
			expect(status.textContent).toContain("Running tests");
		} finally {
			saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
		}
	});

	it("updates just the silent timer each minute and drops the warning on a failed read", async () => {
		vi.useFakeTimers({ now: AT + 10 * 60_000 });
		open({ now: Date.now });
		await settle();
		const turn = { quietSinceMs: AT - 83 * 60_000, turnClock: turnClock(AT), progressUnconfirmed: true as const };
		view?.agentWorks(turn);
		const status = host.querySelector(".chat__status")!;
		expect(status.getAttribute("role")).toBe("status");
		const line = status.querySelector(".working-turn")!;
		const description = status.querySelector(".working-turn__description");
		expect(line.textContent).toBe("No output · 1 hr 23 min");
		expect(description?.textContent).toContain("Check it on the computer.");
		expect(line.querySelector("[data-working-since]")?.getAttribute("aria-live")).toBe("off");
		vi.advanceTimersByTime(60_000);
		view?.agentWorks({ ...turn, turnClock: turnClock(AT + 60_000), programReport: "Running tests" });
		expect(status.querySelector(".working-turn")).toBe(line);
		expect(status.querySelector(".working-turn__description")).toBe(description);
		expect(line.textContent).toBe("No output · 1 hr 24 min");
		view?.agentWorks({ ...turn, quietSinceMs: undefined });
		expect(status.textContent).toBe("Progress unconfirmed");
		view?.agentWorks(turn);
		query.mockRejectedValue(new Error("no route"));
		view?.told();
		await settle();
		expect(status.textContent).toBe("");
	});

	it("shows a quiet heavy-turn waiting line without a spinner and clears it when work resumes", async () => {
		open();
		await settle();
		const clock = turnClock(AT, () => AT);
		view?.agentWorks({
			turnClock: clock,
			heavyTurnWait: { program: "cargo", ahead: 1, sinceMs: AT - 120_000 },
		});
		const status = host.querySelector<HTMLElement>(".chat__status");
		expect(status?.hidden).toBe(false);
		expect(status?.textContent).toBe("Waits for 1 other heavy command, 2\u00A0min so far · cargo");
		expect(status?.querySelector(".dure-loader")).toBeNull();

		view?.agentWorks({ workingSinceMs: AT - 60_000, turnClock: clock });
		expect(status?.textContent).toBe("Working · 1 min");
		expect(status?.querySelector(".dure-loader")).not.toBeNull();
	});

	it("uses the desktop's Korean words and time, including an unconfirmed report without a start", async () => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
		try {
			open();
			await settle();
			const status = () => host.querySelector(".chat__status")?.textContent;
			view?.agentWorks({ workingSinceMs: AT - 64 * 60_000, turnClock: turnClock(AT + 60_000, () => AT) });
			expect(status()).toBe("작업 중 · 1시간 5분");
			view?.agentWorks({ progressUnconfirmed: true, programReport: "테스트" });
			expect(status()).toBe("진행 상태 미확인 · “테스트”");
		} finally {
			saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
		}
	});

	it("quotes one bounded line, keeps counting without a read and stops at the end", async () => {
		vi.useFakeTimers({ now: AT });
		open({ now: Date.now });
		await settle();
		const status = () => host.querySelector<HTMLElement>(".chat__status")!;
		const programReport = `  Run\r\n"a"\u202e\0\u200b\u2028${"🌱".repeat(500)}`;
		const clock = turnClock(AT);
		view?.agentWorks({ workingSinceMs: AT - 600_000, turnClock: clock, programReport });
		expect(status().textContent).toBe(`Working · 10 min · “Run "a" ${"🌱".repeat(271)}…”`);
		view?.agentWorks({ workingSinceMs: AT - 600_000, turnClock: clock, progressUnconfirmed: true });
		expect(status().textContent).toBe("Progress unconfirmed · 10 min");
		vi.advanceTimersByTime(60_000);
		expect(status().textContent).toBe("Progress unconfirmed · 11 min");
		expect(query).toHaveBeenCalledTimes(1);
		view?.agentWorks(false);
		vi.advanceTimersByTime(60_000);
		expect(status().hidden).toBe(true);
		expect(status().textContent).toBe("");
	});

	it.each([-10, 10])("keeps the working line on the computer clock despite a %i minute phone offset", async offset => {
		vi.useFakeTimers({ now: AT + offset * 60_000 });
		open({ now: Date.now });
		await settle();
		const status = () => host.querySelector<HTMLElement>(".chat__status")!;
		const turn = { workingSinceMs: AT };
		view?.agentWorks({ ...turn, turnClock: turnClock(AT) });
		const words = status().querySelector(".working-turn");
		expect(status().textContent).toBe("Working");
		vi.advanceTimersByTime(60_000);
		expect(status().textContent).toBe("Working · 1 min");
		const clock = turnClock(AT + 60_000);
		view?.agentWorks({ ...turn, turnClock: clock });
		expect(status().querySelector(".working-turn")).toBe(words);
		clock.pause();
		vi.advanceTimersByTime(5 * 60_000);
		expect(status().textContent).toBe("Working · 1 min");
		clock.answer(AT + 6 * 60_000);
		expect(status().textContent).toBe("Working · 6 min");
		clock.answer(undefined);
		expect(status().textContent).toBe("Working");
		clock.answer(AT + 6 * 60_000);
		query.mockRejectedValue(new Error("no route"));
		view?.told();
		await settle();
		vi.advanceTimersByTime(60_000);
		expect(status().hidden).toBe(true);
		expect(status().textContent).toBe("");
	});

	it("never counts a turn without the computer clock or after the conversation read fails", async () => {
		vi.useFakeTimers({ now: AT + 10 * 60_000 });
		open({ now: Date.now });
		await settle();
		const status = () => host.querySelector<HTMLElement>(".chat__status")!;
		view?.agentWorks({ workingSinceMs: AT });
		expect(status().textContent).toBe("Working");
		query.mockRejectedValue(new Error("no route"));
		view?.told();
		await settle();
		vi.advanceTimersByTime(5 * 60_000);
		expect(status().hidden).toBe(true);
		expect(status().textContent).toBe("");
	});

	it("shows only verified activity or explicit progress in place until the answer", async () => {
		const pending = (progress: object): PersonalOutcome => ({
			result: { answer: { answer: "messages", with: {
				messages: [mine(1, "Check the build")], progress, more: false,
				receipts: [{ seq: 1, status: "read" }],
			} } },
		});
		const update = "Checked the files. ".padEnd(200, "a");
		const activity = pending({ summary: "Unmarked session text", activityAtMs: AT + 55_000 });
		query.mockResolvedValueOnce(activity).mockResolvedValueOnce(activity).mockResolvedValueOnce(activity)
			.mockResolvedValueOnce(pending({ explicit: true, summary: update, activityAtMs: AT }))
			.mockResolvedValue(page([mine(1, "Check the build"), message(2, "Done")], false, [{ seq: 1, status: "answered" }]));
		let clock = AT + 60_000;
		open({ now: () => clock });
		await settle();
		view?.agentWorks(true);
		const status = host.querySelector(".chat__status")!;
		expect(status.textContent).toBe(t("chat.status.working"));
		for (clock of [AT + 61_000, AT + 67_000]) {
			view?.told();
			await settle();
			expect(status.textContent).toBe("Working · active just now");
		}
		view?.agentWorks({ workingSinceMs: AT });
		view?.told();
		await settle();
		expect(status.querySelector(".talk__report")?.textContent).toBe(update);
		expect(words()).toEqual(["Check the build"]);
		view?.told();
		await settle();
		expect(status.textContent).toBe("Working");
		expect(words()).toEqual(["Check the build", "Done"]);
		expect(sent("post")).toHaveLength(0);
	});

	it("keeps the loader and status for an unchanged turn and only replaces the report when it changes", async () => {
		open();
		await settle();
		const turn = { workingSinceMs: AT, programReport: "⚠️ Retrying ⚠︎" };
		view?.agentWorks(turn);
		const status = host.querySelector<HTMLElement>(".chat__status")!;
		const loader = status.firstElementChild;
		const label = status.querySelector(".working-turn");
		const report = status.querySelector(".talk__report");
		expect(loader).toBeTruthy();
		view?.agentWorks({ ...turn });
		expect(status.firstElementChild).toBe(loader);
		expect(status.querySelector(".talk__report")).toBe(report);
		expect(status.textContent).toBe("Working · “⚠️ Retrying ⚠︎”");
		view?.agentWorks({ ...turn, programReport: "Testing" });
		expect(status.firstElementChild).toBe(loader);
		expect(status.querySelector(".working-turn")).toBe(label);
		expect(status.textContent).toBe("Working · “Testing”");
		view?.agentWorks({ ...turn, progressUnconfirmed: true });
		expect(status.contains(loader)).toBe(false);
		expect(status.textContent).toBe("Progress unconfirmed · “⚠️ Retrying ⚠︎”");
		expect(status.querySelector(".talk__report")).toBe(report);
		view?.agentWorks(turn);
		expect(status.querySelector(".talk__report")).toBe(report);
		expect(status.querySelector(".dure-loader")).toBeTruthy();
		expect(status.textContent).toBe("Working · “⚠️ Retrying ⚠︎”");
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
		const caption = host.querySelector(".chat__row:last-child .chat__meta-text")!;
		expect(caption.children).toHaveLength(2);
		expect(caption.children[0].textContent).toBe(t("talk.delivery.other", { agent: "login-fix" }));
		expect(caption.children[1].textContent).toMatch(/AM|PM/);
		query.mockResolvedValue(page([mine(1, "First")]));
		view?.told();
		await settle();
		expect(host.textContent).not.toContain(
			t("talk.delivery.step", { agent: "login-fix" }),
		);
	});

	it("names Antigravity's limit menu and reset time, keeping Open terminal (#5049)", async () => {
		const resetAt = Date.now() + 30 * 60_000;
		query.mockResolvedValue(
			page([
				mine(1, "Waiting without reset", {
					notDelivered: [{ agent: AGENT, limit: "delivery.limit_menu" }],
				}),
				mine(2, "Waiting with reset", {
					notDelivered: [{ agent: AGENT, limit: "delivery.limit_menu", untilMs: resetAt }],
				}),
			]),
		);
		const openTerminal = vi.fn();
		open({ terminal: () => openTerminal });
		await settle();
		expect(host.textContent).toContain("Waits until Antigravity's limit menu is closed");
		expect(host.textContent).toContain("Waits until Antigravity's limit menu is closed (the limit resets at ");
		const button = host.querySelector<HTMLButtonElement>(".chat__meta .talk__terminal");
		expect(button).not.toBeNull();
		button?.click();
		expect(openTerminal).toHaveBeenCalledOnce();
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

	it("shows a server agent's question, leave too, by its words, and sends the person's words with no choice of theirs (#2825)", async () => {
		const ask = {
			response: { kind: "select", minSelections: 1, maxSelections: 1,
				options: [{ id: "publish", label: "Publish" }, { id: "wait", label: "Not now" }] },
			permission: true,
			state: "open",
		};
		query.mockResolvedValue(page([message(2, "May I publish the docs?", { ask })]));
		open({ computer: "Build server" });
		await settle();
		expect(words().join("\n")).toContain("May I publish the docs?");
		// Words the person writes go as words: they take no choice for them.
		await write("Yes, publish.");
		expect(sent("post")).toEqual([
			{ do: "post", conversation: "cnv-1", body: "Yes, publish.", clientId: "answer-1", readThrough: 2 },
		]);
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

	it.each([
		["en", "login-fix didn't get this."],
		["ko", "login-fix에게 전달되지 않았습니다."],
	] as const)("shows a final refusal separately from pending delivery in %s", async (language, refusal) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		try {
			query.mockResolvedValue(page([mine(1, "First", {
				notDelivered: [{ agent: AGENT, limit: "delivery.failed" }],
			})]));
			open();
			await settle();
			expect(host.textContent).toContain(refusal);
			expect(host.textContent).not.toContain(t("talk.delivery.other", { agent: "login-fix" }));
			expect(host.querySelector(".talk__again")).toBeNull();
			expect(sent("post")).toEqual([]);
		} finally {
			saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
		}
	});

	it.each([
		["delivery.person_prompt", "team.notDelivered.personPrompt"],
		["delivery.agent_exited", "team.notDelivered.agentExited"],
		["delivery.write_failed", "team.notDelivered.writeFailed"],
		// What this app doesn't know reads as it always did.
		["delivery.moon_phase", "talk.delivery.other"],
	])("says why the agent never got a message: %s", async (limit, key) => {
		query.mockResolvedValue(page([mine(1, "Please check the build", { notDelivered: [{ agent: AGENT, limit }] })]));
		open();
		await settle();
		expect(host.textContent).toContain(t(key, { agent: "login-fix" }));
		// A receipt under "didn't get this" would say the opposite.
		expect(host.textContent).not.toContain(t("talk.receipt.saved"));
		expect(sent("post")).toEqual([]);
	});

	describe("Send again under a message its agent never got", () => {
		const FOUR = ["delivery.person_prompt", "delivery.agent_exited", "delivery.write_failed", "delivery.unconfirmed"];
		const NAME = `again-m-1-${AGENT}`;
		const missed = (limit = "delivery.write_failed", more: object = {}) =>
			mine(1, "Please check the build", { clientId: "first", notDelivered: [{ agent: AGENT, limit }], ...more });
		/** The new message, as the computer shows it. */
		const stands = (more: object = {}) => mine(2, "Please check the build", { clientId: NAME, ...more });
		const buttons = () =>
			[...host.querySelectorAll<HTMLButtonElement>("button")].filter((each) => each.textContent === t("team.notDelivered.sendAgain"));
		const why = () => host.querySelector(".chat__messages [role=status]")?.textContent;
		const lost = () => t("team.notDelivered.writeFailed", { agent: "login-fix" });
		const shows = async (messages: object[], options: Partial<TalkViewOptions> = {}) => {
			query.mockResolvedValue(page(messages));
			open(options);
			await vi.waitFor(() => expect(words()).toHaveLength(messages.length));
		};
		const reopen = async (options: Partial<TalkViewOptions> = {}) => {
			view?.dispose();
			host.replaceChildren();
			open(options);
			await vi.waitFor(() => expect(words()).not.toEqual([]));
		};

		it.each(FOUR)("ends the line for %s, and no other line", async (limit) => {
			await shows([missed(limit)]);
			expect(buttons()).toHaveLength(1);
			const line = buttons()[0].parentElement!;
			expect(line.textContent).toMatch(/login-fix.*Send again$/s);
			// The time under the message is a line of its own.
			expect(line.nextElementSibling?.textContent).toMatch(/AM|PM/);
		});

		it.each(["delivery.waiting", "agent.step", "agent.approval", "agent.question"])("isn't there for %s", async (limit) => {
			await shows([missed(limit)]);
			expect(host.textContent).toContain("login-fix");
			expect(buttons()).toEqual([]);
		});

		it("changes nothing for a computer that doesn't say these reasons, or says one this app doesn't know", async () => {
			await shows([missed("delivery.moon_phase"), mine(2, "Sent long ago")]);
			const line = host.querySelector(".chat__meta-text")!.children[0];
			expect(line.textContent).toBe(t("talk.delivery.other", { agent: "login-fix" }));
			expect(buttons()).toEqual([]);
		});

		it("posts the same words as a new message, under the name the desktop gives it", async () => {
			await shows([missed()]);
			buttons()[0].click();
			await vi.waitFor(() => expect(sent("post")).toHaveLength(1));
			expect(sent("post")).toEqual([
				{ do: "post", conversation: "cnv-1", body: "Please check the build", clientId: NAME },
			]);
			expect(sentAgainAs({ id: "m-1" } as TeamMessage, AGENT)).toBe(NAME);
		});

		it("can't be pressed again while it goes, and leaves once the new message stands", async () => {
			let taken: (outcome: PersonalOutcome) => void = () => {};
			command.mockImplementation((asked) =>
				asked.do === "post" ? new Promise((resolve) => (taken = resolve)) : Promise.resolve(DONE));
			await shows([missed()]);
			const [button] = buttons();
			button.click();
			button.click();
			await vi.waitFor(() => expect(sent("post")).toHaveLength(1));
			expect(button.disabled).toBe(true);
			// A read meanwhile gives it no second button.
			query.mockResolvedValue(page([missed(), message(2, "Working on something else")]));
			view?.told();
			await vi.waitFor(() => expect(words()).toHaveLength(2));
			expect(buttons().map((each) => each.disabled)).toEqual([true]);

			query.mockRejectedValue(new Error("no route"));
			taken(DONE);
			// The computer has it: it shows at once, though no read brings it yet.
			await vi.waitFor(() => expect(host.querySelector(".chat__outgoing")!.textContent).toContain("Please check the build"));
			expect(buttons()).toEqual([]);
			expect(host.textContent).not.toContain(lost());

			query.mockResolvedValue(page([missed(), message(2, "Working on something else"), mine(3, "Please check the build", { clientId: NAME })]));
			view?.told();
			await vi.waitFor(() => expect(words()).toHaveLength(3));
			expect(host.querySelector(".chat__outgoing")!.textContent).toBe("");
			expect(host.textContent).not.toContain(lost());
			expect(sent("post")).toHaveLength(1);
		});

		it("says no more of it once the new message stands, whoever sent it and also when opened again", async () => {
			const kept = vi.fn();
			await shows([missed(), stands()], { keep: kept });
			expect(host.textContent).not.toContain(lost());
			expect(buttons()).toEqual([]);
			await reopen();
			expect(host.textContent).not.toContain(lost());
			// Nor from what was kept, while the computer is away.
			query.mockRejectedValue(new Error("no route"));
			await reopen({ kept: kept.mock.calls[0][0] });
			expect(words()).toHaveLength(2);
			expect(host.textContent).not.toContain(lost());
			// The new message's own loss is said under it, with its own button.
			query.mockResolvedValue(page([missed(), stands({ notDelivered: [{ agent: AGENT, limit: "delivery.write_failed" }] })]));
			view?.told();
			await vi.waitFor(() => expect(buttons()).toHaveLength(1));
			expect(buttons()[0].closest(".chat__row")).toBe(host.querySelectorAll(".chat__messages .chat__row")[1]);
		});

		it.each([
			["couldn't be reached", () => Promise.reject(new Error("no route")), "talk.refused.unreachable"],
			["didn't confirm it", async () => ({ failed: "unavailable" }) as const, "talk.refused.unconfirmed"],
			["refused it", async () => ({ result: { refused: { refused: "denied" } } }), "talk.refused.other"],
		])("is back, and says why, where the computer %s", async (_, answers, key) => {
			await shows([missed()]);
			command.mockImplementation(answers as () => Promise<PersonalOutcome>);
			buttons()[0].click();
			await vi.waitFor(() => expect(why()).toBe(t(key, { computer: "Laptop" })));
			expect(buttons().map((each) => each.disabled)).toEqual([false]);
			expect(host.textContent).toContain(lost());
			// The next press goes under the same name, and takes the words away.
			command.mockResolvedValue(DONE);
			query.mockResolvedValue(page([missed(), stands()]));
			buttons()[0].click();
			expect(why()).toBe("");
			await vi.waitFor(() => expect(buttons()).toEqual([]));
			expect(sent("post").map((each) => "clientId" in each && each.clientId)).toEqual([NAME, NAME]);
		});

		it("leaves what is typed and attached as it is, whether it goes or not", async () => {
			const item = { id: "item-1", name: "plan.pdf", file: new Blob(["plan"]) };
			left = { text: "Half a thought", items: [item] };
			await shows([missed()]);
			const field = () => [input().value, host.querySelector(".chat__picture-name")?.textContent, note().hidden, left?.items?.length];
			const before = field();
			expect(before).toEqual(["Half a thought", "plan.pdf", true, 1]);
			command.mockRejectedValue(new Error("no route"));
			buttons()[0].click();
			expect(field()).toEqual(before);
			await vi.waitFor(() => expect(why()).toBe(t("talk.refused.unreachable", { computer: "Laptop" })));
			expect(field()).toEqual(before);
			command.mockResolvedValue(DONE);
			query.mockResolvedValue(page([missed(), stands()]));
			buttons()[0].click();
			await vi.waitFor(() => expect(words()).toHaveLength(2));
			expect(field()).toEqual(before);
		});

		it("is offered for no chosen answer, quote, secret, deleted message or somebody else's", async () => {
			await shows([
				missed("delivery.write_failed", { answers: { seq: 1, value: { kind: "select", optionIds: ["a"] } } }),
				missed("delivery.write_failed", { id: "m-2", seq: 2, clientId: `offer-${"a".repeat(32)}` }),
				missed("delivery.write_failed", { id: "m-3", seq: 3, deletedAtMs: AT }),
				missed("delivery.write_failed", { id: "m-4", seq: 4, author: AGENT }),
				missed("delivery.write_failed", { id: "m-5", seq: 5, answers: { seq: 1 } }),
			]);
			expect(host.textContent).toContain(lost());
			expect(buttons()).toEqual([]);
		});

		it("is offered nowhere the phone may not write: a removed agent, a server's files, a thread", async () => {
			await shows([missed()], { row: { ...row, with: [{ ...row.with[0], here: false }] } });
			expect(host.textContent).toContain(lost());
			expect(buttons()).toEqual([]);

			const attachments = [{ id: "a", name: "a.pdf", mediaType: "application/pdf", bytes: 2, sha256: "00" }];
			query.mockResolvedValue(page([missed("delivery.write_failed", { attachments })]));
			await reopen({ files: false });
			expect(buttons()).toEqual([]);

			// A phone's post can't name a thread, and elsewhere it would be another message.
			query.mockResolvedValue(page([missed("delivery.write_failed", { threadRoot: 7 })]));
			await reopen();
			expect(host.textContent).toContain(lost());
			expect(buttons()).toEqual([]);

			query.mockResolvedValue(page([missed()]));
			await reopen({ files: false });
			expect(buttons()).toHaveLength(1);
		});

		it("is a button that names its agent where there are several, each on its own", async () => {
			await shows([missed()]);
			expect(buttons()[0].type).toBe("button");
			expect(buttons()[0].hasAttribute("aria-label")).toBe(false);

			const other = { principal: "prn-docs", kind: "agent", agentId: "agent-docs", name: "docs-search" } as const;
			const both = missed("", { notDelivered: [
				{ agent: AGENT, limit: "delivery.write_failed" },
				{ agent: other.principal, limit: "delivery.agent_exited" },
			] });
			query.mockResolvedValue(page([both]));
			await reopen({ row: { ...row, with: [row.with[0], other] } });
			expect(buttons().map((each) => each.getAttribute("aria-label"))).toEqual(["Send again · login-fix", "Send again · docs-search"]);
			// The one that went leaves; the other's stays.
			query.mockResolvedValue(page([both, stands({ clientId: "again-m-1-prn-docs" })]));
			buttons()[1].click();
			await vi.waitFor(() => expect(buttons()).toHaveLength(1));
			expect(sent("post")).toEqual([expect.objectContaining({ clientId: "again-m-1-prn-docs" })]);
			expect(host.textContent).toContain(lost());
		});

		it("is as tall as a finger needs, and looks no taller than the other actions", async () => {
			const css = readFileSync(join(import.meta.dirname, "chatView.css"), "utf8");
			const styles = document.head.appendChild(document.createElement("style"));
			styles.textContent = css;
			await shows([missed()]);
			const [button] = buttons();
			expect(getComputedStyle(button).minHeight).toBe("32px");
			expect(getComputedStyle(button).position).toBe("relative");
			const [, reach] = /\.talk__again::after \{[^}]*inset: -(\d+)px 0;/.exec(css)!;
			expect(32 + 2 * Number(reach)).toBeGreaterThanOrEqual(44);
			styles.remove();
		});

		it("keeps the focus when a message above it reads differently", async () => {
			await shows([message(1, "Working"), missed("delivery.write_failed", { seq: 2 })]);
			const [button] = buttons();
			button.focus();
			query.mockResolvedValue(page([message(1, "Working on it"), missed("delivery.write_failed", { seq: 2 })]));
			view?.told();
			await vi.waitFor(() => expect(host.textContent).toContain("Working on it"));
			expect(buttons()).toEqual([button]);
			expect(document.activeElement).toBe(button);
		});

		it("says it in Korean too", async () => {
			saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
			try {
				await shows([missed()]);
				expect(buttons().map((each) => each.textContent)).toEqual(["다시 보내기"]);
			} finally {
				saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
			}
		});

		it("is waited for by whoever closes the conversation", async () => {
			let taken: (outcome: PersonalOutcome) => void = () => {};
			await shows([missed()]);
			expect(view?.sent()).toBeUndefined();
			command.mockImplementation(() => new Promise((resolve) => (taken = resolve)));
			buttons()[0].click();
			await vi.waitFor(() => expect(sent("post")).toHaveLength(1));
			const gone = view?.sent();
			expect(gone).toBeDefined();
			taken(DONE);
			await gone;
			expect(view?.sent()).toBeUndefined();
		});

		describe("with files", () => {
			const SHOT = Uint8Array.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2]);
			const PLAN = Uint8Array.from([0x25, 0x50, 0x44, 0x46, 3]);
			const kept = new Map([["att-1", { name: "shot.png", mediaType: "image/png", bytes: SHOT }], ["att-2", { name: "plan.pdf", mediaType: "application/pdf", bytes: PLAN }]]);
			const attachments = [...kept].map(([id, { name, mediaType, bytes }]) => ({
				id, name, mediaType, bytes: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex"),
			}));
			let gone: PersonalOutcome | undefined;
			const takes = async (asked: PersonalCommand): Promise<PersonalOutcome> => {
				if (asked.do === "upload_begin") return { result: { upload: asked.clientId } };
				if (asked.do === "upload_part") return { result: { received: asked.offset + atob(asked.data).length } };
				if (asked.do === "upload_end") return { result: { reply: { reply: "uploaded", attachment: `new-${asked.upload}` } } };
				return DONE;
			};

			beforeEach(async () => {
				gone = undefined;
				command.mockImplementation(takes);
				query.mockImplementation(async (asked) => {
					if (asked.read !== "file") return page([missed("delivery.write_failed", { attachments })]);
					const file = attachments.find(({ id }) => id === asked.attachment)!;
					return gone ?? { result: { file, data: bytesToBase64(kept.get(asked.attachment)!.bytes), more: false } };
				});
				open({ pictures: createImageCache() });
				await vi.waitFor(() => expect(buttons()).toHaveLength(1));
			});

			it("takes the same files along, under names both devices give them", async () => {
				buttons()[0].click();
				await vi.waitFor(() => expect(sent("post")).toHaveLength(1));
				expect(sent("upload_begin")).toEqual(attachments.map(({ name, bytes, sha256 }, at) => ({
					do: "upload_begin", conversation: "cnv-1", name, bytes, sha256, clientId: `${NAME}-f${at}`,
				})));
				expect(sent("upload_part").map((each) => "data" in each && each.data)).toEqual([SHOT, PLAN].map((bytes) => bytesToBase64(bytes)));
				expect(sent("post")).toEqual([
					expect.objectContaining({ body: "Please check the build", clientId: NAME, attachments: [`new-${NAME}-f0`, `new-${NAME}-f1`] }),
				]);
			});

			it("says so where a file is refused, and posts nothing without it", async () => {
				command.mockImplementation(async (asked) =>
					asked.do === "upload_begin" ? { result: { refused: { refused: "disk_low" } } } : takes(asked));
				buttons()[0].click();
				await vi.waitFor(() => expect(why()).toBe(t("talk.refused.noRoom", { computer: "Laptop" })));
				expect(buttons()[0].disabled).toBe(false);
				expect(sent("post")).toEqual([]);
			});

			it.each([
				[{ result: { refused: { refused: "not_found" } } }, `${t("talk.file.gone")} ${t("talk.refused.unsent")}`],
				[{ failed: "unavailable" } as const, t("talk.refused.unsent")],
			])("says so where a file can't be read any more: %j", async (outcome, said) => {
				gone = outcome;
				buttons()[0].click();
				await vi.waitFor(() => expect(why()).toBe(said));
				expect(buttons()[0].disabled).toBe(false);
				expect(sent("upload_begin")).toEqual([]);
				expect(sent("post")).toEqual([]);
			});
		});
	});

	it("leaves an unconfirmed message for the person to send again by hand", async () => {
		query.mockResolvedValue(page([mine(1, "Please check the build", {
			notDelivered: [{ agent: AGENT, limit: "delivery.unconfirmed" }],
		})]));
		open();
		await settle();
		expect(host.textContent).toContain(t("talk.delivery.unconfirmed", { agent: "login-fix" }));
		expect(host.textContent).not.toContain(t("talk.delivery.other", { agent: "login-fix" }));
		expect(sent("post")).toEqual([]);
		view?.told();
		await settle();
		expect(sent("post")).toEqual([]);
		await write("Please check the build");
		expect(sent("post")).toEqual([
			{ do: "post", conversation: "cnv-1", body: "Please check the build", clientId: "answer-1" },
		]);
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

	it("checks the latest page before resending even when a delivery poll is queued", async () => {
		vi.useFakeTimers();
		const rest = Array.from({ length: 49 }, (_, i) => message(i + 2, `Update ${i}`));
		const first = [mine(1, "Earlier", { notDelivered: [{ agent: AGENT, limit: "delivery.unconfirmed" }] }), ...rest];
		query.mockResolvedValueOnce(page(first));
		open();
		await settle();

		// The post arrived, but its confirmation and the first read after it fail.
		command.mockResolvedValueOnce({ failed: "unavailable" });
		let finish!: (outcome: PersonalOutcome) => void;
		query.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
		await write("Run lint.");
		await vi.advanceTimersByTimeAsync(6_000);
		const latest = [...rest, mine(51, "Run lint.", { clientId: "answer-1" })];
		query.mockImplementation(async (ask) => page(ask.read === "timeline" && ask.range === "latest" ? latest : first, true));
		await write("Run lint.\nAnd the tests.");
		finish({ failed: "unavailable" });
		await view!.sent();
		expect(sent("post").map((each) => "body" in each && each.body)).toEqual(["Run lint.", "And the tests."]);
		expect(sent("post")[1]).toMatchObject({ clientId: "answer-2" });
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

	it("draws what the agent asks between the messages and the box, again only where it changed (#3113)", async () => {
		let card: HTMLElement | undefined;
		const asks = vi.fn(() => card?.cloneNode(true) as HTMLElement | undefined);
		const ask = (text: string) => {
			const item = document.createElement("li");
			item.dataset.request = text;
			item.append(Object.assign(document.createElement("button"), { textContent: text }));
			return item;
		};
		open({ asks });
		await settle();
		const slot = () => host.querySelector<HTMLElement>(".talk__asks")!;
		expect(slot().hidden).toBe(true);
		expect(slot().nextElementSibling?.classList.contains("chat__note")).toBe(true);

		card = ask("Allow once");
		view?.asked();
		expect(slot().hidden).toBe(false);
		const shown = slot().querySelector("button");
		expect(shown?.textContent).toBe("Allow once");
		view?.asked();
		// The same card: the button under the finger stays the one drawn.
		expect(slot().querySelector("button")).toBe(shown);

		card = undefined;
		view?.asked();
		expect(slot().hidden).toBe(true);
		expect(slot().children).toHaveLength(0);
		expect(words()).toEqual(["Fix it.", "A or B?"]);
	});

	describe("with files", () => {
		const attach = async (...names: string[]) => {
			const picker = host.querySelector<HTMLInputElement>("input[type=file]")!;
			const files = names.map((name) => new File([`what ${name} says`], name));
			Object.defineProperty(picker, "files", { configurable: true, value: files });
			picker.dispatchEvent(new Event("change"));
			await vi.waitFor(() => expect(attached()).toEqual(expect.arrayContaining(names)));
		};
		const attached = () => [...host.querySelectorAll(".chat__picture-name")].map((each) => each.textContent);
		const press = () => host.querySelector<HTMLButtonElement>(".chat__send")!;
		const posts = () => sent("post").map((each) => ("attachments" in each ? each.attachments : undefined));
		/** The computer takes each file, and names it by what it was sent as. */
		const takes = async (asked: PersonalCommand): Promise<PersonalOutcome> => {
			if (asked.do === "upload_begin") return { result: { upload: asked.name } };
			if (asked.do === "upload_part") return { result: { received: asked.offset + atob(asked.data).length } };
			if (asked.do === "upload_end") return { result: { reply: { reply: "uploaded", attachment: `att-${asked.upload}` } } };
			return DONE;
		};

		beforeEach(() => {
			command.mockImplementation(takes);
		});

		it("sends them before the answer that carries them, and says how far it is", async () => {
			open();
			await settle();
			expect(press().disabled).toBe(true);
			await attach("plan.pdf", "notes.md");
			// Files need no words with them.
			expect(press().disabled).toBe(false);
			let go: () => void = () => {};
			command.mockImplementation(async (asked) => {
				if (asked.do === "upload_begin" && asked.name === "notes.md") await new Promise<void>((resolve) => (go = resolve));
				return takes(asked);
			});
			press().click();
			const outgoing = () => host.querySelector(".chat__outgoing")!;
			await vi.waitFor(() => expect(outgoing().textContent).toContain(t("talk.sending", { percent: 50 })));
			expect([...outgoing().querySelectorAll(".chat__file-name")].map((each) => each.textContent)).toEqual([
				"plan.pdf",
				"notes.md",
			]);
			expect(attached()).toEqual([]);
			expect(sent("post")).toEqual([]);
			go();
			await vi.waitFor(() => expect(posts()).toEqual([["att-plan.pdf", "att-notes.md"]]));
			expect(sent("post")[0]).toMatchObject({ body: "", clientId: "answer-1" });
			await vi.waitFor(() => expect(left).toBeUndefined());
		});

		it("gives words and files back when one could not go, and sends nothing without it", async () => {
			open();
			await settle();
			await attach("plan.pdf");
			command.mockResolvedValue({ failed: "invalid_request" });
			await write("Here is the plan.");
			await vi.waitFor(() => expect(note().textContent).toBe(t("talk.refused.update", { computer: "Laptop" })));
			expect(input().value).toBe("Here is the plan.");
			expect(attached()).toEqual(["plan.pdf"]);
			expect(sent("post")).toEqual([]);

			command.mockImplementation(takes);
			press().click();
			await vi.waitFor(() => expect(posts()).toEqual([["att-plan.pdf"]]));
			expect(attached()).toEqual([]);
		});

		it("stops when the person takes it back, and the field holds it all again", async () => {
			open();
			await settle();
			await attach("plan.pdf");
			command.mockImplementation((asked) => (asked.do === "upload_part" ? new Promise(() => {}) : takes(asked)));
			await write("Here is the plan.");
			const cancel = () => host.querySelector<HTMLButtonElement>(".chat__outgoing .chat__meta-link");
			await vi.waitFor(() => expect(sent("upload_part")).toHaveLength(1));
			expect(cancel()?.textContent).toBe(t("chat.queue.cancel"));
			cancel()!.click();
			await vi.waitFor(() => expect(attached()).toEqual(["plan.pdf"]));
			expect(input().value).toBe("Here is the plan.");
			expect(note().hidden).toBe(true);
			expect(host.querySelector(".chat__outgoing")?.textContent).toBe("");
			expect(sent("post")).toEqual([]);
		});

		it("sends an unconfirmed answer's files no second time, and takes them out once it arrived", async () => {
			open();
			await settle();
			await attach("plan.pdf");
			const lost = (asked: PersonalCommand) => (asked.do === "post" ? Promise.resolve({ failed: "unavailable" } as const) : takes(asked));
			command.mockImplementation(lost);
			await write("Here.");
			await vi.waitFor(() => expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" })));
			expect(attached()).toEqual(["plan.pdf"]);
			press().click();
			await vi.waitFor(() => expect(posts()).toHaveLength(2));
			await vi.waitFor(() => expect(attached()).toEqual(["plan.pdf"]));
			const names = sent("post").map((each) => "clientId" in each && each.clientId);
			expect(names).toEqual(["answer-1", "answer-1"]);
			expect(posts()[1]).toEqual(["att-plan.pdf"]);
			expect(sent("upload_begin")).toHaveLength(1);

			await attach("more.md");
			query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "Here.", { clientId: "answer-1" })]));
			view?.told();
			await vi.waitFor(() => expect(attached()).toEqual(["more.md"]));
			expect(input().value).toBe("");
			expect(note().hidden).toBe(true);
		});

		it("sends them no second time where only the answer didn't get through", async () => {
			open();
			await settle();
			await attach("plan.pdf");
			command.mockImplementation((asked) => (asked.do === "post" ? Promise.reject(new Error("no route")) : takes(asked)));
			await write("Here.");
			await vi.waitFor(() => expect(attached()).toEqual(["plan.pdf"]));
			expect(note().textContent).toBe(t("talk.refused.unreachable", { computer: "Laptop" }));
			// Nor once it was made shorter. One the computer let go of goes again.
			const refused = (refusal: object) => async (asked: PersonalCommand) =>
				asked.do === "post" ? { result: { refused: refusal } } : takes(asked);
			for (const [refusal, why] of [
				[{ refused: "invalid_body", why: "too_long" }, "talk.refused.tooLong"],
				[{ refused: "unknown_attachment" }, "talk.refused.other"],
			] as const) {
				command.mockImplementation(refused(refusal));
				press().click();
				await vi.waitFor(() => expect(note().textContent).toBe(t(why, { computer: "Laptop" })));
				expect(attached()).toEqual(["plan.pdf"]);
			}
			expect(sent("upload_begin")).toHaveLength(1);
			command.mockImplementation(takes);
			press().click();
			await vi.waitFor(() => expect(left).toBeUndefined());
			expect(posts()).toHaveLength(4);
			expect(sent("upload_begin")).toHaveLength(2);
		});

		it("says that they are gone once the app has ended, until they are attached again", async () => {
			left = { text: "Here.", answer: { text: "Here.", clientId: "answer-0", files: ["c-1"] }, filesLost: ["c-1"] };
			open();
			await settle();
			expect(input().value).toBe("Here.");
			expect(note().textContent).toBe(t("talk.filesLost"));
			view?.dispose();
			expect(left?.filesLost).toEqual(["c-1"]);
			host.replaceChildren();
			open();
			await attach("plan.pdf");
			expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));
			expect(left?.filesLost).toBeUndefined();
		});

		it("says so no longer of files that had arrived, and still of the others", async () => {
			const answer = { text: "Here.", clientId: "answer-0", files: ["c-1"] };
			query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "Here.", { clientId: "answer-0" })]));
			left = { text: "Here.\nAnd these.", answer, filesLost: ["c-1", "c-2"] };
			open();
			await settle();
			expect(input().value).toBe("And these.");
			expect(note().textContent).toBe(t("talk.filesLost"));
			expect(left).toEqual({ text: "And these.", filesLost: ["c-2"] });
			view?.dispose();
			host.replaceChildren();

			left = { text: "Here.\nThanks.", answer, filesLost: ["c-1"] };
			open();
			await settle();
			expect(input().value).toBe("Thanks.");
			expect(note().hidden).toBe(true);
		});

		it("doesn't send files attached again when the answer with them had arrived", async () => {
			left = { text: "Here.", answer: { text: "Here.", clientId: "answer-0", files: ["c-1"] }, filesLost: ["c-1"] };
			query.mockRejectedValue(new Error("no route"));
			open();
			await settle();
			await attach("plan.pdf");
			query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "Here.", { clientId: "answer-0" })]));
			press().click();
			await vi.waitFor(() => expect(note().textContent).toBe(t("talk.refused.arrived")));
			expect(input().value).toBe("");
			expect(attached()).toEqual(["plan.pdf"]);
			expect(sent("upload_begin")).toEqual([]);
			// They are another message after all.
			press().click();
			await vi.waitFor(() => expect(posts()).toEqual([["att-plan.pdf"]]));
		});

		it("sends only the file that was added to an answer that had arrived", async () => {
			open();
			await settle();
			await attach("plan.pdf");
			command.mockImplementation((asked) => (asked.do === "post" ? Promise.resolve({ failed: "unavailable" }) : takes(asked)));
			query.mockRejectedValue(new Error("no route"));
			await write("Here.");
			await vi.waitFor(() => expect(attached()).toEqual(["plan.pdf"]));
			await attach("more.md");
			command.mockImplementation(takes);
			query.mockResolvedValue(page([message(2, "A or B?"), mine(3, "Here.", { clientId: "answer-1" })]));
			press().click();
			await vi.waitFor(() => expect(posts()).toEqual([["att-plan.pdf"], ["att-more.md"]]));
			expect(sent("post")[1]).toMatchObject({ body: "", clientId: "answer-2" });
		});

		it("finds them in the field again when the conversation is opened again", async () => {
			open({ draft: { read: () => left, write: (draft) => (left = draft) } });
			await settle();
			await attach("plan.pdf");
			command.mockImplementation((asked) => (asked.do === "upload_part" ? new Promise(() => {}) : takes(asked)));
			await write("Here.");
			await vi.waitFor(() => expect(sent("upload_part")).toHaveLength(1));
			view?.dispose();
			await vi.waitFor(() => expect(sent("upload_cancel")).toHaveLength(1));
			host.replaceChildren();
			open();
			expect(attached()).toEqual(["plan.pdf"]);
			expect(input().value).toBe("Here.");
			expect(sent("post")).toEqual([]);
		});

		it("says why a file was not attached", async () => {
			open();
			await settle();
			const picker = host.querySelector<HTMLInputElement>("input[type=file]")!;
			Object.defineProperty(picker, "files", { configurable: true, value: [new File([], "empty.txt")] });
			picker.dispatchEvent(new Event("change"));
			await vi.waitFor(() => expect(note().textContent).toBe(t("chat.files.problem.empty")));
			expect(note().hidden).toBe(false);
		});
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
		expect(host.querySelector(".talk__reply")).toBeNull();
	});

	describe("replying to a specific message", () => {
		const replyButtons = () => [...host.querySelectorAll<HTMLButtonElement>(".talk__reply")];
		const replyBar = () => host.querySelector<HTMLElement>(".talk__reply-bar")!;
		const replyBarQuote = () => host.querySelector<HTMLButtonElement>(".talk__reply-bar-quote")!;
		const replyBarClear = () => host.querySelector<HTMLButtonElement>(".talk__reply-bar-clear")!;

		const openWithDraft = (options: Partial<TalkViewOptions> = {}) =>
			open({
				draft: {
					read: () => left,
					write: (draft) => {
						const empty =
							draft.text.trim() === "" &&
							(draft.items?.length ?? 0) === 0 &&
							draft.replyTo === undefined &&
							draft.answer === undefined;
						left = empty ? undefined : draft;
					},
				},
				...options,
			});

		it("picks the older of two grouped messages, sends its sequence, and shows a jumpable quote", async () => {
			query.mockResolvedValue(
				page([
					message(1, "First update: migration ready."),
					message(2, "Second update: lint passed."),
				]),
			);
			command.mockResolvedValue(DONE);
			openWithDraft();
			await settle();

			// Both grouped messages offer Reply.
			expect(replyButtons().map((each) => each.dataset.replySeq)).toEqual(["1", "2"]);

			// Draft text and an attachment stay intact when selecting Reply.
			input().value = "Ship that one.";
			input().dispatchEvent(new Event("input"));
			const fileInput = host.querySelector<HTMLInputElement>('input[type="file"]')!;
			Object.defineProperty(fileInput, "files", {
				value: [new File(["plan"], "plan.pdf", { type: "application/pdf" })],
				configurable: true,
			});
			fileInput.dispatchEvent(new Event("change"));
			await settle();

			replyButtons()[0].click();
			expect(replyBar().hidden).toBe(false);
			expect(replyBarQuote().textContent).toBe("login-fix: First update: migration ready.");
			expect(replyButtons()[0].getAttribute("aria-pressed")).toBe("true");
			expect(input().value).toBe("Ship that one.");
			expect(host.querySelector(".chat__picture-name")?.textContent).toBe("plan.pdf");

			// Switching target or cancelling keeps the draft and attachments.
			replyButtons()[1].click();
			expect(replyBarQuote().textContent).toBe("login-fix: Second update: lint passed.");
			replyBarClear().click();
			expect(replyBar().hidden).toBe(true);
			expect(input().value).toBe("Ship that one.");
			expect(host.querySelector(".chat__picture-name")?.textContent).toBe("plan.pdf");

			// Pick the older message again and send (with Escape check first).
			replyButtons()[0].click();
			input().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
			expect(replyBar().hidden).toBe(true);
			expect(input().value).toBe("Ship that one.");

			replyButtons()[0].click();
			command.mockImplementation(async (asked) => {
				if (asked.do === "upload_begin") return { result: { upload: "u-1" } };
				if (asked.do === "upload_part") return { result: { received: 4 } };
				if (asked.do === "upload_end") return { result: { reply: { reply: "uploaded", attachment: "att-1" } } };
				return DONE;
			});
			query.mockResolvedValue(
				page([
					message(1, "First update: migration ready."),
					message(2, "Second update: lint passed."),
					mine(3, "Ship that one.", { clientId: "answer-1", answers: { seq: 1 } }),
				]),
			);
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await vi.waitFor(() => expect(sent("post")).toHaveLength(1));
			await settle();

			expect(sent("post")).toEqual([
				{
					do: "post",
					conversation: "cnv-1",
					body: "Ship that one.",
					clientId: "answer-1",
					readThrough: 2,
					attachments: ["att-1"],
					answers: { seq: 1 },
				},
			]);
			expect(replyBar().hidden).toBe(true);

			// The stored reply renders its quote and tapping it focuses the target row.
			const quoteLink = host.querySelector<HTMLButtonElement>(".talk__quote-link")!;
			expect(quoteLink.textContent).toBe("login-fix: First update: migration ready.");
			const targetRow = host.querySelector<HTMLElement>('.chat__messages > [data-seq="1"]')!;
			const focus = vi.spyOn(targetRow, "focus");
			quoteLink.click();
			expect(focus).toHaveBeenCalled();
		});

		it("never turns a targeted reply into a plain message on an older host", async () => {
			query.mockResolvedValue(page([message(1, "First update."), message(2, "Second update.")]));
			command.mockImplementation(async (asked) =>
				asked.do === "post" ? { failed: "invalid_request" } : DONE,
			);
			openWithDraft();
			await settle();

			replyButtons()[0].click();
			await write("Ship it.");

			expect(sent("post")).toEqual([
				{
					do: "post",
					conversation: "cnv-1",
					body: "Ship it.",
					clientId: "answer-1",
					readThrough: 2,
					answers: { seq: 1 },
				},
			]);
			expect(note().textContent).toBe(t("talk.refused.replyUpdate", { computer: "Laptop" }));
			// Draft text and reply target stay intact so the user chooses next.
			expect(input().value).toBe("Ship it.");
			expect(replyBar().hidden).toBe(false);
			expect(left?.replyTo).toBe(1);
		});

		it("retries a targeted reply after a lost response with the same clientId and no duplicate", async () => {
			const messages = [message(1, "First update."), message(2, "Second update.")];
			query.mockResolvedValue(page(messages));
			command.mockImplementation(async (asked) =>
				asked.do === "post" ? { failed: "unavailable" } : DONE,
			);
			openWithDraft();
			await settle();

			replyButtons()[0].click();
			await write("Go ahead.");

			expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));
			expect(input().value).toBe("Go ahead.");
			expect(replyBar().hidden).toBe(false);
			expect(left?.replyTo).toBe(1);
			expect(left?.answer).toEqual({ text: "Go ahead.", clientId: "answer-1", replyTo: 1 });

			// Retrying sends the exact same clientId and answers sequence.
			command.mockResolvedValue(DONE);
			query.mockResolvedValue(
				page([...messages, mine(3, "Go ahead.", { clientId: "answer-1", answers: { seq: 1 } })]),
			);
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await settle();

			expect(sent("post")).toEqual([
				{
					do: "post",
					conversation: "cnv-1",
					body: "Go ahead.",
					clientId: "answer-1",
					readThrough: 2,
					answers: { seq: 1 },
				},
				{
					do: "post",
					conversation: "cnv-1",
					body: "Go ahead.",
					clientId: "answer-1",
					readThrough: 2,
					answers: { seq: 1 },
				},
			]);
			expect(input().value).toBe("");
			expect(replyBar().hidden).toBe(true);
		});

		it("keeps question cards separate from the composer's reply target", async () => {
			query.mockResolvedValue(
				page([
					message(1, "Status update from earlier."),
					message(2, "Which option?", {
						ask: {
							state: "open",
							response: {
								kind: "select",
								minSelections: 1,
								maxSelections: 1,
								options: [
									{ id: "a", label: "Option A" },
									{ id: "b", label: "Option B" },
								],
							},
						},
					}),
				]),
			);
			command.mockResolvedValue(DONE);
			openWithDraft();
			await settle();

			replyButtons()[0].click();
			input().value = "Note about status update";
			input().dispatchEvent(new Event("input"));

			// Answering the question card sends its structured value without disturbing the reply draft.
			host.querySelector<HTMLButtonElement>(".talk-question__option")!.click();
			await settle();

			expect(sent("post")).toEqual([
				{
					do: "post",
					conversation: "cnv-1",
					body: "",
					clientId: "answer-1",
					answers: { seq: 2, value: { kind: "select", optionIds: ["a"] } },
				},
			]);
			expect(input().value).toBe("Note about status update");
			expect(replyBar().hidden).toBe(false);
			expect(replyBarQuote().textContent).toBe("login-fix: Status update from earlier.");
		});

		it("keeps a persisted reply target when its message is earlier than the loaded page", async () => {
			left = { text: "Referring back.", replyTo: 1 };
			query.mockResolvedValue(page([message(60, "Much later update.")], true));
			command.mockResolvedValue(DONE);
			openWithDraft();
			await settle();

			expect(replyBar().hidden).toBe(false);
			expect(replyBarQuote().textContent).toBe(t("chat.quoteEarlier"));
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await vi.waitFor(() => expect(sent("post")).toHaveLength(1));
			await settle();

			expect(sent("post")).toEqual([
				{
					do: "post",
					conversation: "cnv-1",
					body: "Referring back.",
					clientId: "answer-1",
					readThrough: 60,
					answers: { seq: 1 },
				},
			]);
		});

		it("draws the sentence of a deleted message quieter than words somebody wrote", async () => {
			query.mockResolvedValue(page([message(1, "Live message."), message(2, "Deleted.", { deletedAtMs: AT })]));
			openWithDraft();
			await settle();
			const quiet = [...host.querySelectorAll(".chat__row--deleted")];
			expect(quiet).toHaveLength(1);
			expect(quiet[0].textContent).toContain(t("talk.deleted"));
			expect(host.textContent).toContain("Live message.");
		});

		it("does not offer Reply on deleted, removed, or password-request messages", async () => {
			query.mockResolvedValue(
				page([
					message(1, "Live message."),
					message(2, "Deleted.", { deletedAtMs: AT }),
					message(3, "Removed.", { deletedAtMs: AT, shownAs: "removed" }),
					message(4, "Needs token.", { ask: { state: "open", response: { kind: "secret" } } }),
					message(5, "Token given.", { ask: { state: "answered", response: { kind: "secret" } } }),
					message(6, "Token withdrawn.", { ask: { state: "withdrawn", response: { kind: "secret" } } }),
					message(7, "Full secret card.", {
						ask: {
							state: "open",
							response: { kind: "secret", label: "NPM token", name: "NPM_TOKEN", command: "npm publish", folder: "/app" },
						},
					}),
				]),
			);
			openWithDraft();
			await settle();
			expect(replyButtons().map((each) => each.dataset.replySeq)).toEqual(["1"]);
		});

		it("keeps an unconfirmed notice when removing the quote while text remains, and surfaces replyNotAllowed with a way on", async () => {
			query.mockResolvedValue(page([message(1, "First update."), message(2, "Second update.")]));
			command.mockImplementation(async (asked) =>
				asked.do === "post" ? { failed: "unavailable" } : DONE,
			);
			openWithDraft();
			await settle();

			replyButtons()[0].click();
			await write("Ship it.");
			expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));

			// Removing the quote while unconfirmed text remains must keep the unconfirmed warning.
			replyBarClear().click();
			expect(replyBar().hidden).toBe(true);
			expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));

			// A phone not allowed to answer sees reply-specific guidance without downgrading.
			command.mockImplementation(async (asked) =>
				asked.do === "post" ? { failed: "phone_not_allowed" } : DONE,
			);
			replyButtons()[0].click();
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await settle();
			expect(note().textContent).toBe(t("talk.refused.replyNotAllowed", { computer: "Laptop" }));
			expect(replyBar().hidden).toBe(false);
			replyBarClear().click();
			expect(note().hidden).toBe(true);
		});

		it("clears the arrived reply target when an unconfirmed targeted reply with a removed file already landed", async () => {
			const messages = [message(1, "First update."), message(2, "Second update.")];
			left = {
				text: "Ship it.",
				replyTo: 1,
				answer: { text: "Ship it.", clientId: "answer-1", files: ["f-1"], replyTo: 1 },
			};
			query.mockResolvedValue(
				page([...messages, mine(3, "Ship it.", { clientId: "answer-1", answers: { seq: 1 } })]),
			);
			command.mockResolvedValue(DONE);
			openWithDraft();
			await settle();

			// Because the page loaded with the arrived answer, settle() cleared both text and replyTo.
			expect(input().value).toBe("");
			expect(replyBar().hidden).toBe(true);
			expect(left).toBeUndefined();

			// Now test the inPlaceOf path directly: initial page didn't show it yet, user taps Send without the file,
			// and the refresh inside inPlaceOf discovers it arrived.
			view?.dispose();
			host.replaceChildren();
			left = {
				text: "Ship it.",
				replyTo: 1,
				answer: { text: "Ship it.", clientId: "answer-2", files: ["f-2"], replyTo: 1 },
			};
			query.mockResolvedValueOnce(page(messages));
			openWithDraft();
			await settle();
			expect(replyBar().hidden).toBe(false);

			query.mockResolvedValue(
				page([...messages, mine(3, "Ship it.", { clientId: "answer-2", answers: { seq: 1 } })]),
			);
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await settle();

			expect(sent("post")).toEqual([]);
			expect(note().textContent).toBe(t("talk.refused.arrived"));
			expect(input().value).toBe("");
			expect(replyBar().hidden).toBe(true);
			expect(left).toBeUndefined();
		});

		it("blocks picking another reply target while a send is pending, and preserves B's text, files, and quote if unconfirmed A later arrives", async () => {
			const messages = [message(1, "Update A."), message(2, "Update B.")];
			query.mockResolvedValue(page(messages));
			let finishA: (outcome: PersonalOutcome) => void = () => {};
			command.mockImplementation((asked) =>
				asked.do === "post" ? new Promise((resolve) => (finishA = resolve)) : Promise.resolve(DONE),
			);
			openWithDraft();
			await settle();

			// Send reply targeting A (seq 1).
			replyButtons()[0].click();
			input().value = "Ship A";
			input().dispatchEvent(new Event("input"));
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await settle();

			// While A is pending, Reply buttons are disabled so B cannot be picked until A settles.
			expect(replyButtons().every((each) => each.disabled)).toBe(true);
			replyButtons()[1].click();
			expect(replyBar().hidden).toBe(true);

			// A loses confirmation: giveBack restores A's words, quote, and clientId, and re-enables Reply.
			finishA({ failed: "unavailable" });
			await settle();
			expect(replyButtons().every((each) => !each.disabled)).toBe(true);
			expect(input().value).toBe("Ship A");
			expect(replyBarQuote().textContent).toBe("login-fix: Update A.");
			expect(left?.replyTo).toBe(1);
			expect(left?.answer).toEqual({ text: "Ship A", clientId: "answer-1", replyTo: 1 });

			// Now the person switches to B, replaces the text with a reply to B, and attaches a file for B.
			replyButtons()[1].click();
			expect(replyBarQuote().textContent).toBe("login-fix: Update B.");
			input().value = "For B";
			input().dispatchEvent(new Event("input"));
			const fileInput = host.querySelector<HTMLInputElement>("input[type=file]")!;
			const bFile = new File(["notes"], "b.txt", { type: "text/plain" });
			Object.defineProperty(fileInput, "files", { configurable: true, value: [bFile] });
			fileInput.dispatchEvent(new Event("change"));
			await vi.waitFor(() => expect(host.querySelector(".chat__picture-name")?.textContent).toBe("b.txt"));

			// A arrives on refresh: settle() clears A's unconfirmed state while keeping B's text, file, and quote.
			query.mockResolvedValue(
				page([...messages, mine(3, "Ship A", { clientId: "answer-1", answers: { seq: 1 } })]),
			);
			view!.told();
			await settle();
			expect(input().value).toBe("For B");
			expect(host.querySelector(".chat__picture-name")?.textContent).toBe("b.txt");
			expect(replyBar().hidden).toBe(false);
			expect(replyBarQuote().textContent).toBe("login-fix: Update B.");
			expect(left?.replyTo).toBe(2);
			expect(left?.answer).toBeUndefined();

			// Sending now uploads B's file and posts "For B" under B (seq 2) with a fresh clientId.
			command.mockImplementation(async (asked) => {
				if (asked.do === "upload_begin") return { result: { upload: "u-b" } };
				if (asked.do === "upload_part") return { result: { received: asked.offset + atob(asked.data).length } };
				if (asked.do === "upload_end") return { result: { reply: { reply: "uploaded", attachment: "att-b" } } };
				return DONE;
			});
			query.mockResolvedValue(
				page([
					...messages,
					mine(3, "Ship A", { clientId: "answer-1", answers: { seq: 1 } }),
					mine(4, "For B", { clientId: "answer-2", answers: { seq: 2 } }),
				]),
			);
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await vi.waitFor(() => expect(sent("post")).toHaveLength(2));

			expect(sent("post")).toEqual([
				{
					do: "post",
					conversation: "cnv-1",
					body: "Ship A",
					clientId: "answer-1",
					readThrough: 2,
					answers: { seq: 1 },
				},
				{
					do: "post",
					conversation: "cnv-1",
					body: "For B",
					clientId: "answer-2",
					readThrough: 2,
					attachments: ["att-b"],
					answers: { seq: 2 },
				},
			]);
		});

		it.each(["send-first", "refresh-first"] as const)(
			"keeps the reply target on appended text when an unconfirmed targeted reply already delivered (%s)",
			async (order) => {
				const messages = [message(1, "Update A."), message(2, "Update B.")];
				query.mockResolvedValue(page(messages));
				command.mockImplementation(async (asked) =>
					asked.do === "post" ? { failed: "unavailable" } : DONE,
				);
				openWithDraft();
				await settle();

				// A loses confirmation, though it actually landed on the computer.
				replyButtons()[0].click();
				await write("Ship A");
				expect(note().textContent).toBe(t("talk.refused.unconfirmed", { computer: "Laptop" }));

				// User appends text while keeping A quoted.
				input().value = "Ship A\nAlso check the logs.";
				input().dispatchEvent(new Event("input"));
				command.mockResolvedValue(DONE);
				query.mockResolvedValue(
					page([...messages, mine(3, "Ship A", { clientId: "answer-1", answers: { seq: 1 } })]),
				);

				if (order === "refresh-first") {
					// Background refresh settles A before Send: appended text and quote stay intact in UI and saved draft.
					view!.told();
					await settle();
					expect(input().value).toBe("Also check the logs.");
					expect(replyBar().hidden).toBe(false);
					expect(replyBarQuote().textContent).toBe("login-fix: Update A.");
					expect(left).toEqual({ text: "Also check the logs.", replyTo: 1 });
				}

				host.querySelector<HTMLButtonElement>(".chat__send")!.click();
				await settle();

				// Only the appended text is posted, and both orders keep answers: { seq: 1 }.
				expect(sent("post")).toEqual([
					{
						do: "post",
						conversation: "cnv-1",
						body: "Ship A",
						clientId: "answer-1",
						readThrough: 2,
						answers: { seq: 1 },
					},
					{
						do: "post",
						conversation: "cnv-1",
						body: "Also check the logs.",
						clientId: "answer-2",
						readThrough: 2,
						answers: { seq: 1 },
					},
				]);
			},
		);

		it("keeps or clears the saved draft's reply target on late completion after dispose", async () => {
			const messages = [message(1, "Update A."), message(2, "Update B.")];
			query.mockResolvedValue(page(messages));
			let finish: (outcome: PersonalOutcome) => void = () => {};
			command.mockImplementation((asked) =>
				asked.do === "post" ? new Promise((resolve) => (finish = resolve)) : Promise.resolve(DONE),
			);
			openWithDraft();
			await settle();

			// Send targeted reply A and leave before confirmation; draft has appended words under A.
			replyButtons()[0].click();
			input().value = "Ship A";
			input().dispatchEvent(new Event("input"));
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await settle();
			view!.dispose();
			left = { text: "Ship A\nAlso check the logs.", answer: left?.answer, replyTo: 1 };

			finish(DONE);
			await settle();
			expect(left).toEqual({ text: "Also check the logs.", replyTo: 1 });

			// When nothing remains in the saved draft, late completion clears the settled quote too.
			host.replaceChildren();
			left = undefined;
			command.mockImplementation((asked) =>
				asked.do === "post" ? new Promise((resolve) => (finish = resolve)) : Promise.resolve(DONE),
			);
			openWithDraft();
			await settle();
			replyButtons()[0].click();
			input().value = "Ship A";
			input().dispatchEvent(new Event("input"));
			host.querySelector<HTMLButtonElement>(".chat__send")!.click();
			await settle();
			view!.dispose();

			finish(DONE);
			await settle();
			expect(left).toBeUndefined();
		});
	});

	describe("copying a whole message (#4837)", () => {
		const copyButtons = () => [...host.querySelectorAll<HTMLButtonElement>(".talk__copy")];

		it("copies the whole text of agent and user messages and places Copy before Reply", async () => {
			const copyText = vi.fn(async () => true);
			query.mockResolvedValue(
				page([
					message(1, "First paragraph.\n\nSecond paragraph."),
					mine(2, "Looks good, ship it."),
				]),
			);
			open({ copyText });
			await settle();

			const rows = [...host.querySelectorAll<HTMLElement>(".chat__messages .chat__row")];
			expect(rows).toHaveLength(2);
			for (const rowEl of rows) {
				const buttons = [...rowEl.querySelectorAll<HTMLButtonElement>(".talk__actions button")];
				expect(buttons.map((each) => each.getAttribute("aria-label"))).toEqual([
					t("common.copy"),
					t("team.message.answer"),
				]);
			}

			copyButtons()[0].click();
			await vi.waitFor(() =>
				expect(copyText).toHaveBeenCalledWith("First paragraph.\n\nSecond paragraph."),
			);
			expect(copyButtons()[0].dataset.copied).toBe("true");

			copyButtons()[1].click();
			await vi.waitFor(() => expect(copyText).toHaveBeenCalledWith("Looks good, ship it."));
			expect(copyButtons()[1].dataset.copied).toBe("true");
		});

		it("omits Copy on deleted, removed, file-only, sent-secret, and secret-card messages, while keeping Copy when closed", async () => {
			const file = [{ id: "f-1", name: "log.txt", mediaType: "text/plain", bytes: 4, sha256: "00" }];
			query.mockResolvedValue(
				page([
					message(1, "Live message."),
					message(2, "Deleted.", { deletedAtMs: AT }),
					message(3, "Removed.", { deletedAtMs: AT, shownAs: "removed" }),
					message(4, "", { attachments: file }),
					mine(5, "Top secret value.", { clientId: `offer-${"a".repeat(32)}` }),
					message(6, "Needs token.", { ask: { state: "open", response: { kind: "secret" } } }),
					message(7, "Needs key.", {
						ask: {
							state: "open",
							response: { kind: "secret", label: "NPM token", name: "NPM_TOKEN", command: "npm publish", folder: "/app" },
						},
					}),
				]),
			);
			open({ row: { ...row, with: [{ ...row.with[0], here: false }] } });
			await settle();

			// Only message 1 offers Copy (even though the conversation is closed and Reply is hidden).
			expect(copyButtons()).toHaveLength(1);
			expect(copyButtons()[0].closest<HTMLElement>(".chat__row")?.dataset.seq).toBe("1");
			expect(host.querySelector(".talk__reply")).toBeNull();
		});
	});
});
