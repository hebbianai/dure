/**
 * Answering what a computer itself asks the person on home: a server's key
 * (#1787), or whether a provider may trust a folder (#3460). The yes always
 * checks the owner, whatever the approval setting; the no lets nothing in and
 * follows the setting.
 */

import type { ApprovalGate } from "./approvalGate";
import { element } from "./dom";

/** What became of the person's answer, under its card. */
export interface HomeAskAnswer {
	readonly state: "sending" | "sent" | "failed";
	/** Why it did not land, as a locale key. */
	readonly problem?: string;
}

/** Home's latest answers, each under the key of the card it answers. */
export type HomeAskAnswers = Readonly<Record<string, HomeAskAnswer>>;

export interface HomeAskPort {
	answers(): HomeAskAnswers;
	update(answers: HomeAskAnswers): void;
	/** The sheet the answer passes. */
	gate(yes: boolean): ApprovalGate;
}

/** One kind of ask. */
export interface HomeAsk<Card> {
	key(card: Card): string;
	/** Whether the phone may say yes. The computer checks again. */
	allows(card: Card): boolean;
	/**
	 * Sends the answer past `gate`. Nothing: the sheet did not pass. `after`
	 * is what the outcome leaves on the card: `sent` takes it away, a problem
	 * says why it stays, and none leaves the card as it was. `readAgain`: the
	 * answer landed, or it may have, and the computer's next list shows it.
	 */
	send(
		gate: ApprovalGate,
		card: Card,
		yes: boolean,
	): Promise<{ after: HomeAskAnswer | undefined; readAgain: boolean } | undefined>;
	/** What the card says when the answer did not reach the computer. */
	readonly failed: string;
}

/** A card's first line: what it is about, and the computer that asks. */
export function askHead(name: string, computer: string): HTMLElement {
	const head = element("div", "work-approval__head work-approval__head--named");
	head.append(
		element("span", "work-approval__agent", name),
		element("span", "work-approval__where", computer),
	);
	return head;
}

/** Answers a card on its computer. Returns whether to read it again. */
export async function answerHomeAsk<Card>(
	ask: HomeAsk<Card>,
	card: Card,
	yes: boolean,
	port: HomeAskPort,
): Promise<boolean> {
	const key = ask.key(card);
	if (port.answers()[key]?.state === "sending") return false;
	if (yes && !ask.allows(card)) return false;
	const settle = (answer: HomeAskAnswer | undefined) => {
		const { [key]: _settled, ...others } = port.answers();
		port.update(answer ? { ...others, [key]: answer } : others);
	};
	settle({ state: "sending" });
	try {
		const answered = await ask.send(port.gate(yes), card, yes);
		settle(answered?.after);
		return answered?.readAgain ?? false;
	} catch {
		settle({ state: "failed", problem: ask.failed });
		return false;
	}
}

export interface HomeAnsweringPort {
	/** The answers changed: home draws again. */
	changed(): void;
	/** The no's sheet: the approval sheet, by the person's setting. */
	approvalGate(): ApprovalGate;
	/** The yes's sheet: a new one each time, whatever the setting. */
	ownerGate(): ApprovalGate;
	/** The computer should be read again. */
	readAgain(): void;
}

/** How long after an answer landed a list may still be from before it. */
const LIST_CATCHES_UP_MS = 10_000;

/** Home's answers to one kind of ask and the way to give one. The answers last
 * while the app runs, like the approvals'. */
export function createHomeAnswering<Card>(ask: HomeAsk<Card>, port: HomeAnsweringPort) {
	let answers: HomeAskAnswers = {};
	const landed = new Map<string, number>();
	return {
		answers: (): HomeAskAnswers => answers,
		/** The same, for the cards the computers list now. An answer that landed
		 * is over once its card left the list, or is listed long after: what
		 * was asked waits again. */
		answersFor: (cards: readonly Card[]): HomeAskAnswers => {
			const listed = new Set(cards.map(ask.key));
			const catchingUp = (key: string) =>
				Date.now() - (landed.get(key) ?? 0) < LIST_CATCHES_UP_MS;
			answers = Object.fromEntries(
				Object.entries(answers).filter(
					([key, { state }]) => state !== "sent" || (listed.has(key) && catchingUp(key)),
				),
			);
			return answers;
		},
		answer: (card: Card, yes: boolean): void => {
			void answerHomeAsk(ask, card, yes, {
				answers: () => answers,
				update: (next) => {
					answers = next;
					const key = ask.key(card);
					if (next[key]?.state === "sent") {
						landed.set(key, Date.now());
						// The same list again draws nothing by itself.
						setTimeout(port.changed, LIST_CATCHES_UP_MS);
					} else landed.delete(key);
					port.changed();
				},
				gate: (yes) => (yes ? port.ownerGate() : port.approvalGate()),
			}).then((readAgain) => {
				if (readAgain) port.readAgain();
			});
		},
	};
}
