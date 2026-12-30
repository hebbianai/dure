import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { t } from "./i18n";
import type { PersonalCommand, PersonalOutcome, PersonalQuery } from "./personalCommands";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";
import type { QuestionDraft } from "./talkQuestion";
import { createTalkView } from "./talkView";
import type { TalkController } from "./talkViewOptions";
import type { TalkViewOptions } from "./talkViewOptions";

const AT = new Date(2026, 11, 22, 9, 30).getTime();
const AGENT = "prn-agent";

const row: TeamRecentConversation = {
	conversation: "cnv-1",
	kind: "dm",
	with: [{ principal: AGENT, kind: "agent", agentId: "agent-login", name: "login-fix" }],
	newest: { seq: 2, atMs: AT, author: AGENT, text: "A or B?", files: 0 },
	unread: 1,
	asking: 1,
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
const page = (...messages: object[]): PersonalOutcome => ({
	result: { answer: { answer: "messages", with: { messages, more: false } } },
});
const POSTED: PersonalOutcome = { result: { reply: { reply: "posted", seq: 3 } } };

const option = (id: string, label: string) => ({ id, label });
const choice = (most = 1) => ({
	kind: "select",
	options: [option("o1", "Keep the old login"), option("o2", "Move to the new one"), option("o3", "Ask me later")],
	minSelections: 1,
	maxSelections: most,
});
const form = { kind: "fields", fields: [{ id: "branch", label: "Which branch?" }, { id: "note", label: "Anything else?" }] };
const asking = (response: object, state = "open", more: object = {}) =>
	message(2, "Which way?", { ask: { response, state, ...more } });

const settle = async () => {
	for (let turn = 0; turn < 40; turn += 1) await Promise.resolve();
};

describe("talkQuestion", () => {
	const query = vi.fn<(query: PersonalQuery) => Promise<PersonalOutcome>>();
	const command = vi.fn<(command: PersonalCommand) => Promise<PersonalOutcome>>();
	let host: HTMLElement;
	let view: TalkController | undefined;
	let names = 0;

	const open = async (options: Partial<TalkViewOptions> = {}) => {
		view = createTalkView({
			row,
			computer: "Laptop",
			query,
			command,
			keep: () => {},
			draft: { read: () => undefined, write: () => {} },
			copyText: async () => true,
			showFile: async () => {},
			now: () => AT + 60_000,
			answerId: () => {
				names += 1;
				return `answer-${names}`;
			},
			...options,
		});
		view.mount(host);
		view.setVisible(true);
		await settle();
	};
	const card = () => host.querySelector<HTMLElement>(".talk-question")!;
	const options = () => [...card().querySelectorAll<HTMLElement>(".talk-question__option, .talk-question__line")];
	/** Drawn as chips, which look pressable, or as plain lines. */
	const chips = () => card().querySelectorAll(".agent-chat__option").length;
	const pick = async (label: string) => {
		options().find((each) => each.textContent === label)!.click();
		await settle();
	};
	const send = () => card().querySelector<HTMLButtonElement>(".talk-question__send")!;
	const note = () => card().querySelector(".talk-question__note")?.textContent;
	const posts = () => command.mock.calls.map(([each]) => each).filter((each) => each.do === "post");
	const type = (index: number, text: string) => {
		const input = card().querySelectorAll("input")[index]!;
		input.value = text;
		input.dispatchEvent(new Event("input"));
	};

	beforeEach(() => {
		names = 0;
		query.mockReset().mockResolvedValue(page(mine(1, "Fix the login."), asking(choice())));
		command.mockReset().mockResolvedValue(POSTED);
		host = document.body.appendChild(document.createElement("div"));
	});

	afterEach(() => {
		view?.dispose();
		view = undefined;
		host.remove();
	});

	it("sizes both kinds of choices above the base agent chat rule regardless of stylesheet order", () => {
		const styles = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "talkQuestion.css"), "utf8");
		const rule = /\.agent-chat__option\.talk-question__option \{([^}]*)\}/.exec(styles)?.[1];
		expect(rule).toContain("min-height: 44px");
		expect(rule).toContain("border-radius: 22px");
	});

	it("answers a single choice with one tap, then shows it chosen once the computer settled it", async () => {
		await open();
		expect(options().map((each) => each.tagName)).toEqual(["BUTTON", "BUTTON", "BUTTON"]);
		expect(card().querySelector(".talk-question__send")).toBeNull();
		query.mockResolvedValue(
			page(
				mine(1, "Fix the login."),
				asking(choice(), "answered", { settledBy: 3 }),
				mine(3, "", { answers: { seq: 2, value: { kind: "select", optionIds: ["o2"] } } }),
			),
		);
		await pick("Move to the new one");
		expect(posts()).toEqual([
			{
				do: "post",
				conversation: "cnv-1",
				body: "",
				clientId: "answer-1",
				answers: { seq: 2, value: { kind: "select", optionIds: ["o2"] } },
			},
		]);
		// Nothing left to press, and what was chosen is marked.
		expect(card().querySelector("button")).toBeNull();
		const chosen = options().filter((each) => each.getAttribute("aria-current") === "true");
		expect(chosen.map((each) => each.textContent)).toEqual(["Move to the new one"]);
		expect(chosen[0]!.querySelector(".glyph")).not.toBeNull();
		// The others step back.
		expect(card().querySelector(".talk-question__options--settled")).not.toBeNull();
		expect(options().filter((each) => each.querySelector(".glyph"))).toEqual(chosen);
	});

	it("keeps the structured answer when a question also carries suggested replies", async () => {
		query.mockResolvedValue(page({ ...asking(choice()), choices: ["A", "B"] }));
		await open();
		expect(host.querySelector(".talk__suggestions")).toBeNull();
		expect(chips()).toBe(3);
		await pick("Keep the old login");
		expect(posts()).toEqual([{
			do: "post", conversation: "cnv-1", clientId: "answer-1", body: "",
			answers: { seq: 2, value: { kind: "select", optionIds: ["o1"] } },
		}]);
	});

	it("sends several choices together, in the question's order, once enough are chosen", async () => {
		query.mockResolvedValue(page(asking(choice(2))));
		await open();
		expect(send().disabled).toBe(true);
		await pick("Ask me later");
		const pressed = options().find((each) => each.textContent === "Ask me later")!;
		expect(pressed.getAttribute("aria-pressed")).toBe("true");
		// The check the settled card wears; shown only while pressed.
		expect(pressed.querySelector(".glyph")).not.toBeNull();
		await pick("Keep the old login");
		// The same button, changed in place.
		expect(options()).toContain(pressed);
		expect(send().disabled).toBe(false);
		send().click();
		await settle();
		expect(posts()[0]).toMatchObject({ answers: { seq: 2, value: { kind: "select", optionIds: ["o1", "o3"] } } });
	});

	it("sends the fields as filled in, each trimmed, once one is", async () => {
		query.mockResolvedValue(page(asking(form)));
		await open();
		expect(send().disabled).toBe(true);
		type(0, "  main ");
		expect(send().disabled).toBe(false);
		send().click();
		await settle();
		expect(posts()[0]).toMatchObject({
			body: "",
			answers: { seq: 2, value: { kind: "fields", values: [{ id: "branch", value: "main" }, { id: "note", value: "" }] } },
		});
	});

	it("keeps what is typed in a field, and the keyboard, while a read draws its row again", async () => {
		query.mockResolvedValue(page(asking(form)));
		await open();
		type(0, "release");
		const input = card().querySelector("input")!;
		input.focus();
		// The agent says more: the question's time moves to the newer message.
		query.mockResolvedValue(page(asking(form), message(3, "Take your time.")));
		view!.told();
		await settle();
		expect(card().querySelector("input")).toBe(input);
		expect(input.value).toBe("release");
		expect(document.activeElement).toBe(input);
	});

	it("keeps what was chosen and typed after the person leaves the conversation and comes back", async () => {
		const questionDrafts = new Map<number, QuestionDraft>();
		query.mockResolvedValue(page(asking(form)));
		await open({ questionDrafts });
		type(1, "after lunch");
		view!.dispose();
		await open({ questionDrafts });
		expect([...card().querySelectorAll("input")].map((input) => input.value)).toEqual(["", "after lunch"]);
	});

	it("sends an unconfirmed answer under its name after the person comes back", async () => {
		const questionDrafts = new Map<number, QuestionDraft>();
		await open({ questionDrafts });
		command.mockResolvedValueOnce({ failed: "unavailable" });
		await pick("Keep the old login");
		view!.dispose();
		await open({ questionDrafts });
		expect(note()).toBe(t("talk.question.unconfirmed", { computer: "Laptop" }));
		await pick("Keep the old login");
		expect(posts().map((each) => each.do === "post" && each.clientId)).toEqual(["answer-1", "answer-1"]);
	});

	it("waits until the computer says it takes answers, and then takes them", async () => {
		let unanswered: { readonly why?: string } | undefined = {};
		await open({ unanswered: () => unanswered });
		expect(options().map((each) => each.tagName)).toEqual(["LI", "LI", "LI"]);
		expect(note()).toBeUndefined();
		unanswered = undefined;
		view!.asked();
		expect(options().map((each) => each.tagName)).toEqual(["BUTTON", "BUTTON", "BUTTON"]);
		unanswered = { why: "talk.question.update" };
		view!.asked();
		expect(note()).toBe(t("talk.question.update", { computer: "Laptop" }));
	});

	it("shows what a field holds where nothing can be filled in", async () => {
		const suggested = { ...form, fields: [{ ...form.fields[0]!, value: "main" }, form.fields[1]!] };
		query.mockResolvedValue(page(asking(suggested)));
		await open({ unanswered: () => ({ why: "talk.question.server" }) });
		expect([...card().querySelectorAll(".talk-question__value")].map((each) => each.textContent)).toEqual(["main"]);
	});

	it.each([
		["an older computer", "talk.question.update"],
		["a server", "talk.question.server"],
	])("shows the choices of %s without anything to press, and why", async (_, unanswered) => {
		await open({ unanswered: () => ({ why: unanswered }) });
		expect(options().map((each) => each.tagName)).toEqual(["LI", "LI", "LI"]);
		expect(card().querySelector("button, input")).toBeNull();
		expect(chips()).toBe(0);
		expect(note()).toBe(t(unanswered, { computer: "Laptop" }));
	});

	it("keeps what was chosen when the computer refuses the whole answer, and says to update it", async () => {
		command.mockResolvedValue({ failed: "invalid_request" });
		await open();
		await pick("Keep the old login");
		expect(card().querySelector("button")).toBeNull();
		const chosen = options().filter((each) => each.getAttribute("aria-current") === "true");
		expect(chosen.map((each) => each.textContent)).toEqual(["Keep the old login"]);
		expect(chosen[0]!.querySelector(".glyph")).not.toBeNull();
		expect(chips()).toBe(0);
		expect(note()).toBe(t("talk.question.update", { computer: "Laptop" }));
	});

	it("sends the person to the computer while this phone may not answer", async () => {
		command.mockResolvedValue({ failed: "phone_not_allowed" });
		await open();
		await pick("Keep the old login");
		expect(note()).toBe(t("answer.phoneNotAllowed"));
	});

	it("keeps what was typed when the computer refuses the whole answer", async () => {
		query.mockResolvedValue(page(asking(form)));
		command.mockResolvedValue({ failed: "invalid_request" });
		await open();
		type(0, "main");
		type(1, "after lunch");
		send().click();
		await settle();
		const values = [...card().querySelectorAll(".talk-question__value")].map((each) => each.textContent);
		expect(values).toEqual(["main", "after lunch"]);
		expect(note()).toBe(t("talk.question.update", { computer: "Laptop" }));
	});

	it("sends an unconfirmed answer again under its name, and a new one under a new name", async () => {
		// After what it showed was marked read.
		await open();
		command.mockResolvedValueOnce({ failed: "unavailable" });
		await pick("Keep the old login");
		expect(note()).toBe(t("talk.question.unconfirmed", { computer: "Laptop" }));
		command.mockResolvedValueOnce({ failed: "unavailable" });
		await pick("Keep the old login");
		await pick("Ask me later");
		expect(posts().map((each) => each.do === "post" && each.clientId)).toEqual(["answer-1", "answer-1", "answer-2"]);
	});

	it("says nothing more of an unconfirmed answer once a read shows it taken", async () => {
		await open();
		command.mockResolvedValueOnce({ failed: "unavailable" });
		await pick("Keep the old login");
		const chose = { seq: 2, value: { kind: "select", optionIds: ["o1"] } };
		query.mockResolvedValue(
			page(asking(choice(), "answered", { settledBy: 3 }), mine(3, "Keep the old login", { answers: chose })),
		);
		view!.told();
		await settle();
		expect(note()).toBeUndefined();
		expect(card().querySelector(".glyph")).not.toBeNull();
	});

	it("does not ask to resend when the conversation confirms the answer before the post times out", async () => {
		await open();
		let finish!: (outcome: PersonalOutcome) => void;
		command.mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
		await pick("Keep the old login");

		const answers = { seq: 2, value: { kind: "select", optionIds: ["o1"] } };
		query.mockResolvedValue(page(
			asking(choice(), "answered", { settledBy: 3 }),
			mine(3, "Keep the old login", { clientId: "answer-1", answers }),
		));
		view!.told();
		await settle();
		expect(options()[0].getAttribute("aria-current")).toBe("true");
		finish({ failed: "unavailable" });
		await settle();
		expect(note()).toBeUndefined();
		expect(card().querySelector("button")).toBeNull();
	});

	it("says nothing more of an answer another device gave first, and reads the conversation again", async () => {
		command.mockResolvedValue({ result: { schemaVersion: 1, refused: { refused: "invalid_answer", why: "settled" } } });
		await open();
		const reads = query.mock.calls.length;
		await pick("Keep the old login");
		expect(note()).toBeUndefined();
		expect(query.mock.calls.length).toBeGreaterThan(reads);
	});

	it("shows the other device's answer when the question is on an older page", async () => {
		const updates = Array.from({ length: 50 }, (_, index) => message(index + 3, "Update"));
		const more = (...messages: object[]) => ({ result: { answer: { answer: "messages", with: { messages, more: true } } } });
		query.mockResolvedValue(more(...updates));
		await open();
		query.mockResolvedValueOnce(page(mine(1, "Fix the login."), asking(choice())));
		host.querySelector<HTMLButtonElement>(".agent-chat__older")!.click();
		await settle();

		const answer = mine(53, "Move to the new one", { answers: { seq: 2, value: { kind: "select", optionIds: ["o2"] } } });
		query.mockImplementation(async (asked) =>
			asked.read === "timeline" && asked.range !== "latest" && "after" in asked.range && asked.range.after === 1
				? more(asking(choice(), "answered", { settledBy: 53 }), ...updates.slice(0, 49))
				: more(...updates.slice(1), answer),
		);
		command.mockResolvedValue({ result: { refused: { refused: "invalid_answer", why: "settled" } } });
		await pick("Keep the old login");
		expect(card().querySelector("button")).toBeNull();
		expect(card().querySelector('[aria-current="true"]')?.textContent).toBe("Move to the new one");
	});

	it("says when the computer can't be reached and keeps the choice to send again", async () => {
		await open();
		command.mockRejectedValueOnce(new Error("offline"));
		await pick("Keep the old login");
		expect(note()).toBe(t("talk.question.unreachable", { computer: "Laptop" }));
		expect(options()[0]!.getAttribute("aria-pressed")).toBe("true");
		await pick("Keep the old login");
		expect(posts().map((each) => each.do === "post" && each.clientId)).toEqual(["answer-1", "answer-2"]);
	});

	it.each([
		["withdrawn", {}, "team.question.withdrawn"],
		["passed", {}, "team.question.passed"],
		["answered", { settledBy: 3 }, "team.question.answeredInWords"],
	])("says a question %s is settled, with nothing to press", async (state, more, key) => {
		query.mockResolvedValue(page(asking(choice(), state, more), mine(3, "The new one, please.")));
		await open();
		expect(card().querySelector("button")).toBeNull();
		expect(chips()).toBe(0);
		expect(note()).toBe(t(key));
	});

	it("says a newer Dure answers a form this phone can't draw, and draws no card for words alone", async () => {
		query.mockResolvedValue(page(asking({ kind: "a_later_kind" }), message(3, "And this?", { ask: { state: "open" } })));
		await open();
		const cards = host.querySelectorAll(".talk-question");
		expect(cards).toHaveLength(1);
		expect(cards[0]!.textContent).toBe(t("team.question.newerDure"));
		expect(cards[0]!.querySelector("button, input")).toBeNull();
	});

	it.each([
		["a computer that takes answers", undefined],
		["an older computer", { why: "talk.question.update" }],
	])("says where a password, key or code is given, with nothing to press or type, on %s", async (_, unanswered) => {
		query.mockResolvedValue(page(asking({ kind: "secret" })));
		await open({ computer: "design-studio-mac-mini", unanswered: () => unanswered });
		expect(card().textContent).toBe(t("talk.question.giveOn", { computer: "design-studio-mac-mini" }));
		expect(card().querySelector("button, input")).toBeNull();
		// The computer's name is one word of the line, which wraps between words.
		const words = [...card().querySelectorAll(".talk-question__word")].map((each) => each.textContent);
		expect(words.filter((word) => word?.includes("design-studio-mac-mini"))).toHaveLength(1);
	});

	it("breaks a computer's name only where it is wider than the line, and never in its text", async () => {
		const computer = "design-studio-mac-mini-second-floor-meeting-room-by-the-window";
		query.mockResolvedValue(page(asking({ kind: "secret" })));
		await open({ computer });
		// Copied, the name is what the person typed: no joiners, no soft breaks.
		const words = [...card().querySelectorAll(".talk-question__word")].map((each) => each.textContent);
		expect(words).toContain(computer);
		expect(note()).not.toMatch(/[\u00a0\u00ad\u200b-\u200d\u2060\ufeff]/);
		// jsdom lays nothing out: the rule that keeps it on the screen.
		const styles = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "talkQuestion.css"), "utf8");
		const rule = /\.talk-question__word \{([^}]*)\}/.exec(styles)?.[1];
		expect(rule).toContain("max-width: 100%");
		expect(rule).toContain("overflow-wrap: anywhere");
	});

	it("says no more where to give a secret once it is settled", async () => {
		const answer = mine(3, "npm token: given, once", { answers: { seq: 2, value: { kind: "secret", given: true } } });
		query.mockResolvedValue(page(asking({ kind: "secret" }), answer));
		await open();
		expect(note()).toBe(t("talk.question.giveOn", { computer: "Laptop" }));
		query.mockResolvedValue(page(asking({ kind: "secret" }, "answered"), answer));
		view!.told();
		await settle();
		expect(card().textContent).toBe("");
		expect(host.textContent).toContain(`npm token: ${t("team.secret.given")}`);
		query.mockResolvedValue(page(asking({ kind: "secret" }, "withdrawn")));
		view!.told();
		await settle();
		expect(note()).toBe(t("team.question.withdrawn"));
	});

	it.each([
		["en", true, "npm token: given, once", "npm token: Given once"],
		["en", false, "npm token: not given", "npm token: Declined"],
		["en", undefined, "npm token: given, once", "npm token: given, once"],
		["ko", true, "npm token: given, once", "npm token: 한 번 줬습니다"],
		["ko", false, "npm token: not given", "npm token: 거절했습니다"],
		["ko", undefined, "npm token: given, once", "npm token: given, once"],
	] as const)("shows and copies the secret reply in %s (given: %s)", async (language, given, body, expected) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		try {
			const copyText = vi.fn(async () => true);
			const answers = given === undefined ? { seq: 2 } : { seq: 2, value: { kind: "secret", given } };
			// Localizes without the question on the page or any extra label field.
			query.mockResolvedValue(page(mine(3, body, { answers })));
			await open({ copyText });
			const reply = host.querySelector('[data-seq="3"]')!;
			expect(reply.textContent).toContain(expected);
			reply.querySelector<HTMLButtonElement>(".talk__copy")!.click();
			await settle();
			expect(copyText).toHaveBeenCalledWith(expected);
		} finally {
			saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
		}
	});

	it("keeps a secret reply as written when its ending does not match", async () => {
		const reply = mine(3, "original words", { answers: { seq: 2, value: { kind: "secret", given: true } } });
		query.mockResolvedValue(page(asking({ kind: "secret" }, "answered"), reply));
		await open();
		expect(host.textContent).toContain("original words");
	});
});
