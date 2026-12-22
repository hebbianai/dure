import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentQuestionRequest } from "@/lib/agents/questionRequest";
import type { AgentRuntimeState } from "./agentRuntimeState";
import { queueKey } from "./chatQueue";
import { createChatView } from "./chatView";
import { t } from "./i18n";

const DATABASE: AgentQuestionRequest = {
	questions: [
		{
			header: "Database",
			question: "Which database should the service use?",
			options: [
				{ label: "PostgreSQL", description: "Runs as its own server" },
				{ label: "SQLite" },
			],
			otherAnswer: true,
		},
	],
	dialogName: "answer: Which database should the service use?",
};

const waiting = (over: Partial<AgentRuntimeState> = {}): AgentRuntimeState => ({
	lifecycle: "running",
	activity: "waiting",
	attention: "input_required",
	attentionId: "attention-1",
	revision: "1",
	turnCompletedCount: "0",
	questionRequest: DATABASE,
	...over,
});

const controllers: { dispose(): void }[] = [];
afterEach(() => {
	for (const controller of controllers.splice(0)) controller.dispose();
	vi.unstubAllGlobals();
});

function open() {
	const openTerminal = vi.fn();
	const controller = createChatView({
		queueKey: queueKey("hub-1", "box-1", "workspace-1", "session-1"),
		terminalEpoch: "terminal-1",
		fetch: vi.fn(async () => ({ outcome: "transcript" as const, entries: [], history_complete: true })),
		send: vi.fn(),
		copyText: vi.fn(async () => true),
		openTerminal,
		fallBack: vi.fn(),
		pollIntervalMs: 60_000,
	});
	controllers.push(controller);
	const container = document.createElement("div");
	document.body.replaceChildren(container);
	controller.mount(container);
	const card = container.querySelector<HTMLElement>(".chat-question")!;
	const notice = container.querySelector<HTMLElement>(".chat__attention")!;
	const texts = (selector: string) => [...card.querySelectorAll(selector)].map((node) => node.textContent);
	return { controller, card, notice, texts, openTerminal };
}

describe("the question a terminal agent asks", () => {
	it("is shown with its options in the terminal's order, in place of the one-line notice", () => {
		const { controller, card, notice, texts, openTerminal } = open();
		expect(card.hidden).toBe(true);
		controller.observe(waiting());
		expect(card.hidden).toBe(false);
		expect(notice.hidden).toBe(true);
		expect(texts(".chat-question__header")).toEqual(["Database"]);
		expect(texts("h3")).toEqual(["Which database should the service use?"]);
		expect(texts("ol > li")).toEqual([
			"PostgreSQLRuns as its own server",
			"SQLite",
			t("chat.question.ownWords"),
		]);
		expect(card.textContent).toContain(t("chat.question.inTerminal"));
		// Read here, answered there: its one button is the way to the terminal.
		const buttons = card.querySelectorAll("button");
		expect(buttons).toHaveLength(1);
		buttons[0].click();
		expect(openTerminal).toHaveBeenCalledOnce();
	});

	it("shows every question asked at once, and says which take several options", () => {
		const { controller, texts } = open();
		const [database] = DATABASE.questions;
		const checks = { question: "Which checks run?", options: [{ label: "Lint" }, { label: "Tests" }], multiSelect: true as const };
		const words = { question: "What is it called?", options: [], otherAnswer: true as const };
		controller.observe(waiting({ questionRequest: { questions: [database, checks, words] } }));
		expect(texts("h3")).toEqual([database.question, checks.question, words.question]);
		expect(texts(".chat-question__hint")).toEqual([t("chat.question.selectAny")]);
		expect(texts("ol")).toHaveLength(2);
	});

	it("shows the first question whole and counts the rest where they do not fit, until they do", () => {
		const resized: (() => void)[] = [];
		vi.stubGlobal("ResizeObserver", class {
			constructor(callback: () => void) {
				resized.push(callback);
			}
			observe() {}
			disconnect() {}
		});
		const { controller, card } = open();
		const scroll = card.querySelector<HTMLElement>(".chat-question__scroll")!;
		const more = card.querySelector<HTMLElement>(".chat-question__more")!;
		const sections = () => [...scroll.children] as HTMLElement[];
		let height = 150;
		Object.defineProperty(scroll, "clientHeight", { get: () => height });
		Object.defineProperty(scroll, "scrollHeight", { get: () => 100 * sections().filter((each) => !each.hidden).length });
		const ask = (questions: AgentQuestionRequest["questions"], attentionId: string) =>
			controller.observe(waiting({ attentionId, questionRequest: { questions } }));
		const [first] = DATABASE.questions;
		const second = { question: "Deploy now?", options: [{ label: "Yes" }] };
		const third = { question: "Which region?", options: [{ label: "Seoul" }] };
		ask([first, second, third], "attention-1");
		expect(sections().map((each) => each.hidden)).toEqual([false, true, true]);
		expect(more.hidden).toBe(false);
		expect(more.textContent).toBe(t("chat.question.more.other", { n: 2 }));
		height = 300;
		for (const callback of resized) callback();
		expect(sections().map((each) => each.hidden)).toEqual([false, false, false]);
		expect(more.hidden).toBe(true);
		height = 150;
		ask([first, second], "attention-2");
		expect(more.textContent).toBe(t("chat.question.more.one"));
		// One question that is too long scrolls: nothing else is left out.
		height = 50;
		ask([first], "attention-3");
		expect(sections().map((each) => each.hidden)).toEqual([false]);
		expect(more.hidden).toBe(true);
	});

	it("stays as it is while the same question waits, and leaves with it", () => {
		const { controller, card, notice, texts } = open();
		controller.observe(waiting());
		const heading = card.querySelector("h3");
		// The Host names the dialog once the terminal draws it.
		controller.observe(waiting({ revision: "2", questionRequest: { questions: DATABASE.questions } }));
		expect(card.querySelector("h3")).toBe(heading);
		controller.observe(waiting({ revision: "3", attentionId: "attention-2", questionRequest: { questions: [{ question: "Deploy now?", options: [{ label: "Yes" }] }] } }));
		expect(texts("h3")).toEqual(["Deploy now?"]);
		controller.observe(waiting({ revision: "4", activity: "working", attention: "none", questionRequest: undefined }));
		expect(card.hidden).toBe(true);
		expect(notice.hidden).toBe(true);
	});

	it("keeps its place when the app draws the screen anew, as after a look at the terminal", async () => {
		const { controller, card } = open();
		controller.observe(waiting());
		const scroll = card.querySelector<HTMLElement>(".chat-question__scroll")!;
		scroll.scrollTop = 120;
		scroll.dispatchEvent(new Event("scroll"));
		const next = document.createElement("div");
		document.body.replaceChildren(next);
		// A browser forgets a detached node's scroll position.
		scroll.scrollTop = 0;
		controller.mount(next);
		await Promise.resolve();
		expect(next.contains(card)).toBe(true);
		expect(scroll.scrollTop).toBe(120);
		controller.observe(waiting({ revision: "2", attentionId: "attention-2" }));
		expect(scroll.scrollTop).toBe(0);
	});

	it("leaves a question the computer does not carry to the one-line notice", () => {
		const { controller, card, notice } = open();
		controller.observe(waiting({ questionRequest: undefined }));
		expect(card.hidden).toBe(true);
		expect(notice.hidden).toBe(false);
		expect(notice.textContent).toContain(t("chat.attention.asking"));
	});
});
