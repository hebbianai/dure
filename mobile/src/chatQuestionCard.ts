/**
 * The question a terminal agent waits on, shown over the chat's composer: what
 * its provider asks and every option it offers, numbered as the terminal
 * numbers them (#2011). It is read here and answered in the terminal, one tap
 * away, so nothing on it looks like an answer to give. Where several do not
 * fit, it shows the first whole and says how many more there are.
 */

import "./chatQuestionCard.css";
import type { AgentQuestion, PendingQuestion } from "@/lib/agents/questionRequest";
import { element, fadeWhileScrollable, withMessageLang } from "./dom";
import { t } from "./i18n";

export interface QuestionCard {
	readonly node: HTMLElement;
	/** Shows `pending`, or nothing. The same question again leaves the card,
	 * and how far it was scrolled, as it is. */
	show(pending: PendingQuestion | undefined): void;
	/** The card was moved into another tree, which loses how far it was
	 * scrolled: scrolls it back once that tree is in the document. */
	moved(): void;
}

const said = (tag: "span" | "h3", className: string, text: string) =>
	withMessageLang(element(tag, className, text), text);

function questionSection({ header, question, options, multiSelect, otherAnswer }: AgentQuestion): HTMLElement {
	const section = element("div", "chat-question__asked");
	if (header) section.append(said("span", "chat-question__header", header));
	section.append(said("h3", "chat-question__text", question));
	if (multiSelect) section.append(element("p", "chat-question__hint", t("chat.question.selectAny")));
	if (options.length === 0) return section;
	const list = element("ol", "chat-question__options");
	for (const { label, description } of options) {
		const item = element("li");
		item.append(said("span", "chat-question__label", label));
		if (description) item.append(said("span", "chat-question__description", description));
		list.append(item);
	}
	if (otherAnswer) list.append(element("li", "chat-question__other", t("chat.question.ownWords")));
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
	foot.append(element("p", "chat-question__where", t("chat.question.inTerminal")), open);
	node.append(asked, more, foot);
	let shown: string | undefined;
	return {
		node,
		show(pending) {
			const next = pending && JSON.stringify([pending.attentionId, pending.request.questions]);
			if (next === shown) return;
			shown = next;
			node.hidden = pending === undefined;
			asked.replaceChildren(...(pending?.request.questions ?? []).map(questionSection));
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
