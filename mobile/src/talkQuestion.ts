/**
 * The card under an agent's question in a conversation (#2824): its choices,
 * one tap for a single one, or its fields, filled in and sent; once settled,
 * what was chosen or filled in. As the desktop's card (`TeamAsk.tsx`), it
 * shows where the question stands as the computer keeps it, read with the
 * same code (`@/lib/team/askCard`), and decides none of it.
 *
 * The phone answers only where the computer that keeps the conversation takes
 * what was chosen or filled in. Elsewhere the card shows the choices and why,
 * and nothing to press. An answer the computer did not take keeps what was
 * chosen or typed; one whose confirmation was lost keeps its name, so sent
 * again it posts once.
 *
 * Where native entry is unavailable the card still directs the person to
 * the computer. A negotiated secret has its own path in secretCards.ts.
 */

import "./agentChatView.css";
import "./talkQuestion.css";
import { answerFitsResponse } from "@/lib/interactions/interactionProjection";
import { askNoteKey, fieldsAnswer, settledAnswer, withinFieldBytes } from "@/lib/team/askCard";
import type { TeamAnswerGiven, TeamAnswerValue, TeamAskField, TeamAskResponse, TeamMessage } from "@/lib/team/teamModel";
import iconCheck from "./assets/icon-check.svg";
import { element, glyph } from "./dom";
import { t } from "./i18n";
import { UNSURE } from "./personalCommands";

/** How the person settled a question, if they did (`settledAnswer`). */
type Settled = TeamAnswerValue | "words" | undefined;

/** What became of an answer: taken, or why not (no reason: not sent). */
type Told = "done" | { readonly refused: string | undefined };

/** Why the phone doesn't answer a computer's questions now: with the locale
 * key that says so, or without one while that isn't known yet. */
export interface Unanswered {
	readonly why?: string;
}

/** What the person did on one question's card, kept while the app runs, past
 * its conversation's screen: what was chosen and typed, the answer last sent
 * under its name while it isn't known to be taken, and why one wasn't. */
export interface QuestionDraft {
	picked: ReadonlySet<string>;
	typed: Readonly<Record<string, string>>;
	sent?: { readonly clientId: string; readonly value: TeamAnswerGiven };
	/** The computer took it: the next read shows the question answered. */
	taken?: boolean;
	/** Why the last one wasn't taken, as a locale key. */
	line?: string;
}

export interface TalkQuestionsOptions {
	/** What the person calls the computer that keeps the conversation. */
	readonly computer: string;
	/** Why the phone doesn't answer here now; none where it does. Asked each
	 * time a card is drawn. */
	readonly unanswered: () => Unanswered | undefined;
	readonly send: (seq: number, value: TeamAnswerGiven, clientId: string) => Promise<Told>;
	/** Names an answer. */
	readonly answerId: () => string;
	/** A card changed its height. */
	readonly changed: () => void;
	/** Where each question's draft is kept, by its message's number. */
	readonly drafts?: Map<number, QuestionDraft>;
}

export interface TalkQuestions {
	/** How the question of `message` was settled, as `messages` tell it. */
	settled(message: TeamMessage, messages: readonly TeamMessage[] | undefined): Settled;
	/** The card under the agent's `message`, or none: it asks with choices or
	 * fields. The same element each time, drawn anew. */
	card(message: TeamMessage, settled: Settled): HTMLElement | undefined;
	/** Whether the phone answers here may have changed (`unanswered`). */
	recheck(): void;
	/** Settles once the answers on their way went, or didn't. None: none is. */
	pending(): Promise<void> | undefined;
}

/** A computer that doesn't take answers refuses the whole post. */
const UPDATE = "talk.question.update";

/** Why a chosen answer was not taken. One the phone could not send at
 * all has no reason. */
const REFUSED_TEXT: ReadonlyMap<string | undefined, string> = new Map([
	[undefined, "talk.question.unreachable"],
	...[...UNSURE].map((reason) => [reason, "talk.question.unconfirmed"] as const),
	["computer.invalid_request", UPDATE],
	["computer.phone_not_allowed", "answer.phoneNotAllowed"],
]);

export function questionRefusal(reason: string | undefined): string {
	return REFUSED_TEXT.get(reason) ?? "talk.question.other";
}

type Select = Extract<TeamAskResponse, { kind: "select" }>;

/** One question's card, while its conversation's screen is up. */
interface Card {
	readonly root: HTMLElement;
	readonly draft: QuestionDraft;
	message: TeamMessage;
	settled: Settled;
	/** What it was drawn from last. */
	drawn?: string;
	busy: boolean;
	/** The field the person was in, while they are. */
	focused?: HTMLInputElement;
}

/** `text` as one line that wraps only at its spaces, so that a computer's name
 * is never broken at a hyphen or parted from its Korean particle. */
function wholeWords(text: string): HTMLElement {
	const line = element("p", "talk-question__note");
	for (const word of text.split(" ")) {
		if (line.hasChildNodes()) line.append(" ");
		line.append(element("span", "talk-question__word", word));
	}
	return line;
}

const sameValue = (one: TeamAnswerGiven, other: TeamAnswerGiven) => JSON.stringify(one) === JSON.stringify(other);

function sendButton(disabled: boolean, send: () => void): HTMLButtonElement {
	const button = element("button", "pair-button pair-button--solid talk-question__send", t("team.question.send"));
	button.type = "button";
	button.disabled = disabled;
	button.addEventListener("click", send);
	return button;
}

export function createTalkQuestions(options: TalkQuestionsOptions): TalkQuestions {
	const cards = new Map<number, Card>();
	const drafts = options.drafts ?? new Map<number, QuestionDraft>();
	const going = new Set<Promise<void>>();

	function give(card: Card, value: TeamAnswerGiven): void {
		const { draft } = card;
		if (card.busy || draft.taken) return;
		const again = draft.sent && sameValue(draft.sent.value, value) ? draft.sent : undefined;
		const sent = again ?? { clientId: options.answerId(), value };
		Object.assign(draft, { sent, line: undefined });
		card.busy = true;
		redraw(card);
		const one = options.send(card.message.seq, value, sent.clientId).then((told) => {
			card.busy = false;
			// A read may already have settled the question and cleared this attempt.
			if (draft.sent !== sent) return;
			if (told === "done") draft.taken = true;
			else {
				// Not sent at all: only an earlier try can have arrived.
				draft.sent = UNSURE.has(told.refused) ? sent : again;
				// Another device's answer came first: the next read shows it.
				draft.line = told.refused === "invalid_answer.settled" ? undefined : questionRefusal(told.refused);
			}
			redraw(card);
		});
		going.add(one);
		void one.finally(() => going.delete(one));
	}

	function choices(card: Card, response: Select, answers: boolean): HTMLElement[] {
		const { draft } = card;
		const chose = card.settled !== "words" && card.settled?.kind === "select" ? card.settled.optionIds : undefined;
		const chosen = new Set(chose ?? draft.picked);
		const single = response.maxSelections === 1;
		const picked = (): Extract<TeamAnswerGiven, { kind: "select" }> => ({
			kind: "select",
			optionIds: response.options.flatMap(({ id }) => (draft.picked.has(id) ? [id] : [])),
		});
		const send =
			answers && !single
				? sendButton(card.busy || !answerFitsResponse(picked(), response), () => give(card, picked()))
				: undefined;
		// Answered here: chips to press. Settled with a choice: the chips, the
		// others dimmed. Anywhere else: plain lines, nothing that looks pressable.
		const look = answers ? "live" : chose ? "settled" : "plain";
		const chips = look === "plain" ? "" : "agent-chat__options ";
		const group = element(answers ? "div" : "ul", `${chips}talk-question__options talk-question__options--${look}`);
		group.setAttribute("role", answers ? "group" : "list");
		group.setAttribute("aria-label", t("team.question.options"));
		const chip = look === "plain" ? "talk-question__line" : "agent-chat__option talk-question__option";
		for (const option of response.options) {
			const on = chosen.has(option.id);
			const label = [glyph(iconCheck, 14), element("span", undefined, option.label)];
			if (!answers) {
				// Nothing to press: what was chosen, or what may be.
				const shown = element("li", chip);
				if (on) shown.setAttribute("aria-current", "true");
				shown.append(...(on ? label : label.slice(1)));
				group.append(shown);
				continue;
			}
			// One sign for chosen: the check the settled card wears.
			const button = element("button", chip);
			button.append(...label);
			button.type = "button";
			button.setAttribute("aria-pressed", String(on));
			button.disabled = card.busy;
			button.addEventListener("click", () => {
				if (single) {
					draft.picked = new Set([option.id]);
					give(card, picked());
					return;
				}
				const next = new Set(draft.picked);
				if (next.has(option.id)) next.delete(option.id);
				else next.add(option.id);
				draft.picked = next;
				// In place: the button stays the one under the finger.
				button.setAttribute("aria-pressed", String(next.has(option.id)));
				if (send) send.disabled = !answerFitsResponse(picked(), response);
			});
			group.append(button);
		}
		return [group, ...(send ? [send] : [])];
	}

	function fields(card: Card, list: readonly TeamAskField[], answers: boolean): HTMLElement[] {
		const { draft } = card;
		const given = card.settled !== "words" && card.settled?.kind === "fields" ? card.settled.values : undefined;
		const filled = new Map(given?.map(({ id, value }) => [id, value]));
		const send = answers
			? sendButton(card.busy || !fieldsAnswer(list, draft.typed), () => {
					const value = fieldsAnswer(list, draft.typed);
					if (value) give(card, value);
				})
			: undefined;
		const rows = list.map((field) => {
			const row = element(answers ? "label" : "div", "talk-question__field");
			row.append(element("span", "talk-question__label", field.label));
			if (!answers) {
				// What was filled in, or what is filled in now and not taken.
				const value = given ? filled.get(field.id) : (draft.typed[field.id] ?? field.value)?.trim();
				if (value) row.append(element("span", "talk-question__value", value));
				return row;
			}
			const input = element("input", "agent-chat__other talk-question__input");
			input.type = "text";
			input.value = draft.typed[field.id] ?? field.value ?? "";
			input.disabled = card.busy;
			input.addEventListener("input", () => {
				const value = withinFieldBytes(input.value);
				if (value !== input.value) input.value = value;
				draft.typed = { ...draft.typed, [field.id]: value };
				if (send) send.disabled = !fieldsAnswer(list, draft.typed);
			});
			row.append(input);
			return row;
		});
		return [...rows, ...(send ? [send] : [])];
	}

	function draw(card: Card): void {
		const { message, settled, draft } = card;
		const ask = message.ask;
		const response = ask?.response;
		if (!ask || !response) return;
		if (response.kind === "secretElsewhere" && ask.state === "open") {
			card.root.replaceChildren(wholeWords(t("talk.question.giveOn", { computer: options.computer })));
			return;
		}
		const open = ask.state === "open" && !draft.taken;
		const unanswered = options.unanswered();
		const answers = open && unanswered === undefined && draft.line !== UPDATE;
		const why = open && !answers ? unanswered?.why : undefined;
		const parts =
			response.kind === "select"
				? choices(card, response, answers)
				: response.kind === "fields"
					? fields(card, response.fields, answers)
					: [];
		const note = draft.line ?? askNoteKey(ask, settled) ?? why;
		if (note) parts.push(element("p", "talk-question__note", t(note, { computer: options.computer })));
		card.root.replaceChildren(...parts);
	}

	/** Drawn again where it stands, after the person's own change. */
	function redraw(card: Card): void {
		card.drawn = drawnFrom(card);
		draw(card);
		options.changed();
	}

	const drawnFrom = (card: Card) => JSON.stringify([card.message.ask, card.settled, options.unanswered()]);

	/** Draws it again where what it shows changed, and says whether it did. */
	function refresh(card: Card): boolean {
		const from = drawnFrom(card);
		if (from === card.drawn) return false;
		card.drawn = from;
		draw(card);
		return true;
	}

	function cardFor(message: TeamMessage, settled: Settled): Card {
		const known = cards.get(message.seq);
		if (known) return Object.assign(known, { message, settled });
		const draft = drafts.get(message.seq) ?? { picked: new Set<string>(), typed: {} };
		drafts.set(message.seq, draft);
		const root = element("div", "talk-question");
		const card: Card = { root, draft, message, settled, busy: false };
		root.addEventListener("focusin", (event) => {
			if (event.target instanceof HTMLInputElement) card.focused = event.target;
		});
		// Its row drawn anew takes the card out of the page: that is not the
		// person leaving the field.
		root.addEventListener("focusout", () => {
			if (root.isConnected) card.focused = undefined;
		});
		cards.set(message.seq, card);
		return card;
	}

	return {
		settled: (message, messages) => (message.ask ? settledAnswer(message.ask, message.seq, messages) : undefined),
		card(message, settled) {
			if (!message.ask?.response) return undefined;
			const card = cardFor(message, settled);
			// Settled since: the state stands in for what the person did here.
			if (message.ask.state !== "open" && drafts.delete(message.seq))
				Object.assign(card.draft, { picked: new Set<string>(), typed: {}, taken: false, line: undefined, sent: undefined });
			refresh(card);
			// Its row is drawn anew around it: the field the person was in keeps
			// the keyboard.
			const { focused } = card;
			if (focused && card.root.contains(focused) && !focused.isConnected) {
				queueMicrotask(() => {
					if (!focused.isConnected || document.activeElement === focused) return;
					const [start, end] = [focused.selectionStart, focused.selectionEnd];
					focused.focus({ preventScroll: true });
					if (start !== null && end !== null) focused.setSelectionRange(start, end);
				});
			}
			return card.root;
		},
		recheck() {
			const redrawn = [...cards.values()].filter(refresh);
			if (redrawn.length > 0) options.changed();
		},
		pending: () => (going.size > 0 ? Promise.all(going).then(() => undefined) : undefined),
	};
}
