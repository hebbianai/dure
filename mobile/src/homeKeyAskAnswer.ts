/** Answering a server key that waits on the person, from home (#1787). */

import type { ApprovalGate } from "./approvalGate";
import { type KeyAskAnswer, type KeyAskCard, keyAskKey } from "./homeKeyAsk";
import { type HubKeyAnswerOutcome, keyAskCommands } from "./keyAskWire";

/** Home's latest answers, each under the card it answers (`keyAskKey`). */
export type HomeKeyAskAnswers = Readonly<Record<string, KeyAskAnswer>>;

export interface HomeKeyAskPort {
	answers(): HomeKeyAskAnswers;
	update(answers: HomeKeyAskAnswers): void;
	/**
	 * `send` once the owner is checked, or undefined when the check did not
	 * pass. An accept always checks the owner, whatever the approval setting;
	 * a decline trusts nothing and follows the setting.
	 */
	admit<T>(key: string, accept: boolean, send: () => Promise<T>): Promise<T | undefined>;
	send: typeof keyAskCommands.hubSshKeyAnswer;
}

/** What an outcome leaves on the card: `sent` takes it away, a problem says
 * why it stays, and none leaves the card as it was. */
function keyAnswerAfter(outcome: HubKeyAnswerOutcome, accept: boolean): KeyAskAnswer | undefined {
	switch (outcome) {
		case "accepted":
		case "already_trusted":
		case "declined":
			return { state: "sent" };
		// The ask may still wait, or may have moved on: the computer's next
		// list says which, and the card follows it.
		case "stale":
		case "unknown":
			return undefined;
		case "check_on_computer":
			return { state: "failed", problem: "home.keyAsk.onComputer" };
		case "not_unknown":
		case "refused":
			return {
				state: "failed",
				problem: accept ? "home.keyAsk.notTrusted" : "home.keyAsk.notKept",
			};
	}
}

/**
 * Answers a key card on its computer. Returns whether the computer should be
 * read again: the answer landed, or it may have, and the next list shows
 * what became of the ask.
 */
export async function answerHomeKeyAsk(
	card: KeyAskCard,
	accept: boolean,
	port: HomeKeyAskPort,
): Promise<boolean> {
	const key = keyAskKey(card);
	if (port.answers()[key]?.state === "sending") return false;
	// The computer checks again; the phone never offers it.
	if (accept && !card.ask.plain) return false;
	const settle = (answer: KeyAskAnswer | undefined) => {
		const { [key]: _settled, ...others } = port.answers();
		port.update(answer ? { ...others, [key]: answer } : others);
	};
	settle({ state: "sending" });
	let next: KeyAskAnswer | undefined;
	let readAgain = false;
	try {
		const result = await port.admit(key, accept, () =>
			port.send(card.hubId, card.ask, accept),
		);
		if (result) {
			next = keyAnswerAfter(result.outcome, accept);
			readAgain = next?.state !== "failed" || result.outcome === "check_on_computer";
		}
	} catch {
		next = { state: "failed", problem: "home.keyAsk.failed" };
	}
	settle(next);
	return readAgain;
}

export interface HomeKeyAnsweringPort {
	/** The answers changed: home draws again. */
	changed(): void;
	/** A decline's sheet: the approval sheet, by the person's setting. */
	approvalGate(): ApprovalGate;
	/** An accept's sheet: a new one each time, whatever the setting. */
	acceptGate(): ApprovalGate;
	/** The computer should be read again. */
	readAgain(): void;
}

/** Home's answers to server keys and the way to give one. The answers last
 * while the app runs, like the approvals'. */
export function createHomeKeyAnswering(port: HomeKeyAnsweringPort) {
	let answers: HomeKeyAskAnswers = {};
	return {
		answers: (): HomeKeyAskAnswers => answers,
		answer: (card: KeyAskCard, accept: boolean): void => {
			void answerHomeKeyAsk(card, accept, {
				answers: () => answers,
				update: (next) => {
					answers = next;
					port.changed();
				},
				admit: (key, accept, send) => {
					const gate = accept ? port.acceptGate() : port.approvalGate();
					return new Promise((resolve, reject) => {
						gate.answer(key, () => void send().then(resolve, reject), () => resolve(undefined));
					});
				},
				send: keyAskCommands.hubSshKeyAnswer,
			}).then((readAgain) => {
				if (readAgain) port.readAgain();
			});
		},
	};
}
