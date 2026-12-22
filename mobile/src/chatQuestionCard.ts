/**
 * The question a terminal agent waits on, shown over the chat's composer: what
 * its provider asks and every option it offers, numbered as the terminal
 * numbers them (#2011). It is read here and answered in the terminal, one tap
 * away, so nothing on it looks like an answer to give.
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
	const foot = element("div", "chat-question__foot");
	const open = element("button", "chat__approval-action chat__approval-action--primary", t("chat.openTerminal"));
	open.type = "button";
	open.addEventListener("click", openTerminal);
	foot.append(element("p", "chat-question__where", t("chat.question.inTerminal")), open);
	node.append(asked, foot);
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
			asked.dispatchEvent(new Event("scroll"));
		},
		moved() {
			queueMicrotask(() => {
				asked.scrollTop = place;
			});
		},
	};
}
