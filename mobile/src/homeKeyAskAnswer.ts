/** Answering a server key that waits on the person, from home (#1787). */

import { sendKeyAnswer } from "./approvalAnswers";
import type { HomeAsk, HomeAskAnswer } from "./homeAsk";
import { type KeyAskCard, keyAskKey } from "./homeKeyAsk";
import type { HubKeyAnswerResult } from "./keyAskWire";

function keyAnswerAfter(result: HubKeyAnswerResult, accept: boolean): HomeAskAnswer | undefined {
	switch (result.outcome) {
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
			return {
				state: "failed",
				problem: result.phone_not_allowed ? "answer.phoneNotAllowed" : "home.keyAsk.onComputer",
			};
		case "not_unknown":
		case "refused":
			return {
				state: "failed",
				problem: accept ? "home.keyAsk.notTrusted" : "home.keyAsk.notKept",
			};
	}
}

export const homeKeyAsk: HomeAsk<KeyAskCard> = {
	key: keyAskKey,
	allows: (card) => card.ask.plain,
	send: async (gate, card, accept) => {
		const result = await sendKeyAnswer(gate, keyAskKey(card), card.hubId, card.ask, accept);
		if (!result) return undefined;
		const after = keyAnswerAfter(result, accept);
		return {
			after,
			readAgain: after?.state !== "failed" || result.outcome === "check_on_computer",
		};
	},
	failed: "home.keyAsk.failed",
};
