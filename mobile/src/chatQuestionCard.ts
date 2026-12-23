/**
 * The question a terminal agent waits on, shown over the chat's composer: what
 * its provider asks and every option it offers, numbered as the terminal
 * numbers them (#2011). One question that takes one option is answered here,
 * where its computer takes the answer: each option is a button. Any other is
 * read here and answered in the terminal, one tap away, so nothing on it looks
 * like an answer to give. Where several do not fit, it shows the first whole
 * and says how many more there are.
 */

import "./chatQuestionCard.css";
import { type AgentQuestion, answerableQuestion, type PendingQuestion } from "@/lib/agents/questionRequest";
import { questionOptionButton } from "./agentChatPending";
import { element, fadeWhileScrollable, withMessageLang } from "./dom";
import { t } from "./i18n";
import { createRequestPresses } from "./requestPress";

/** How the shown question is answered from here. */
export interface QuestionAnswering {
	/** Names the question among every one this card shows. */
	readonly key: string;
	readonly sending: boolean;
	/** Why the last answer did not land, in the person's words. */
	readonly problem?: string;
	readonly pick: (question: string, option: string) => void;
}

export interface QuestionCard {
	readonly node: HTMLElement;
	/** Shows `pending`, or nothing, to answer here with `answering`. The same
	 * question again leaves the card, and how far it was scrolled, as it is. */
	show(pending: PendingQuestion | undefined, answering?: QuestionAnswering): void;
	/** The card was moved into another tree, which loses how far it was
	 * scrolled: scrolls it back once that tree is in the document. */
	moved(): void;
}

const said = (tag: "span" | "h3", className: string, text: string) =>
	withMessageLang(element(tag, className, text), text);

/** `pick` makes the button of an option that is picked here. */
function questionSection(
	{ header, question, options, multiSelect, otherAnswer }: AgentQuestion,
	pick?: (option: AgentQuestion["options"][number]) => HTMLButtonElement,
): HTMLElement {
	const section = element("div", "chat-question__asked");
	if (header) section.append(said("span", "chat-question__header", header));
	section.append(said("h3", "chat-question__text", question));
	if (multiSelect) section.append(element("p", "chat-question__hint", t("chat.question.selectAny")));
	if (options.length === 0) return section;
	const list = element("ol", "chat-question__options");
	for (const option of options) {
		const { label, description } = option;
		const item = element("li");
		if (pick) item.append(pick(option));
		else item.append(said("span", "chat-question__label", label));
		if (description && !pick) item.append(said("span", "chat-question__description", description));
		list.append(item);
	}
	if (otherAnswer && !pick) list.append(element("li", "chat-question__other", t("chat.question.ownWords")));
	section.append(list);
	return section;
}

const moreText = (n: number) => t(n === 1 ? "chat.question.more.one" : "chat.question.more.other", { n });

export function createQuestionCard(openTerminal: () => void): QuestionCard {
	const node = element("section", "chat-question");
	node.setAttribute("aria-live", "polite");
	node.setAttribute("aria-label", t("chat.question.title"));
	node.hidden = true;
	const asked = element("div", "chat-question__scroll");
	let place = 0;
	asked.addEventListener("scroll", () => {
		if (asked.isConnected) place = asked.scrollTop;
	});
	fadeWhileScrollable(asked, { start: "scroll-fade--start", end: "scroll-fade--end" }, "y");
	const more = element("p", "chat-question__more");
	more.hidden = true;
	/** Every question where all of them fit, else the first and how many more. */
	const fit = () => {
		const rest = [...asked.children].slice(1) as HTMLElement[];
		const showRest = (all: boolean) => {
			for (const section of rest) section.hidden = !all;
			more.hidden = all;
		};
		showRest(true);
		if (rest.length > 0 && asked.scrollHeight > asked.clientHeight + 1) {
			more.textContent = moreText(rest.length);
			showRest(false);
		}
		asked.dispatchEvent(new Event("scroll"));
	};
	// The chat's room and the text's size decide what fits. Neither the chat nor
	// the first question changes size with what `fit` hides, so it never loops.
	const room = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(fit);
	const watchRoom = () => {
		room?.disconnect();
		for (const box of [node.parentElement, asked.firstElementChild]) if (box) room?.observe(box);
	};
	const foot = element("div", "chat-question__foot");
	const open = element("button", "chat__approval-action chat__approval-action--primary", t("chat.openTerminal"));
	open.type = "button";
	open.addEventListener("click", openTerminal);
	const where = element("p", "chat-question__where");
	foot.append(where, open);
	const problem = element("p", "chat__approval-problem");
	problem.setAttribute("role", "alert");
	problem.hidden = true;
	node.append(asked, more, problem, foot);
	let shown: string | undefined;
	const presses = createRequestPresses();
	let answering: QuestionAnswering | undefined;
	/** Sets each option's button by the answer's state. */
	let refreshes: (() => void)[] = [];
	return {
		node,
		show(pending, how) {
			const question = pending && how && answerableQuestion(pending.request);
			answering = question && how;
			const key = answering?.key;
			const next = pending && JSON.stringify([pending.attentionId, pending.request.questions, key]);
			// What went wrong moves the options over it.
			problem.textContent = answering?.problem ?? "";
			problem.hidden = !answering?.problem;
			// A problem's own words already send the person to the terminal.
			where.textContent = !question
				? t("chat.question.inTerminal")
				: question.otherAnswer && !answering?.problem
					? t("chat.question.wordsInTerminal")
					: "";
			presses.place(next ? [next, problem.textContent] : []);
			if (next === shown) {
				for (const refresh of refreshes) refresh();
				return;
			}
			shown = next;
			node.hidden = pending === undefined;
			refreshes = [];
			const pick = question && key
				? (option: AgentQuestion["options"][number]) => {
						const button = questionOptionButton(option, "chat-question");
						refreshes.push(
							presses.wire(button, key, () => answering?.sending === true, () =>
								answering?.pick(question.question, option.label)),
						);
						return button;
					}
				: undefined;
			asked.replaceChildren(...(pending?.request.questions ?? []).map((each) => questionSection(each, pick)));
			open.classList.toggle("chat__approval-action--primary", !pick);
			node.classList.toggle("chat-question--picked-here", pick !== undefined);
			// Another question is read from its first line.
			place = 0;
			asked.scrollTop = 0;
			fit();
			watchRoom();
		},
		moved() {
			queueMicrotask(() => {
				asked.scrollTop = place;
				watchRoom();
			});
		},
	};
}
