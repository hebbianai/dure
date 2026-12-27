// What a start or status answer says of a start's first message, and when New
// may let go of it. The desktop's New and the phone's share this rule, so
// nothing here may reach a client's store.
import { asRecord, nonEmptyString } from "@/lib/payloadGuards";

/** A start that recorded nothing for this long was cut off. Its first use of
 * a provider can download that provider's program, which takes minutes. */
export const CUT_OFF_MS = 10 * 60_000;

/** The parts of a start or status answer that this reads. */
interface StartAnswer {
	readonly receipt?: unknown;
	readonly conversation?: unknown;
}

/** Where a start's first message is kept. The backend writes it there before
 * it launches the agent, and looks it up again for each status: none means
 * that no conversation holds the message. */
export function keptNote({
	conversation,
}: StartAnswer): { readonly conversation: string; readonly seq: number } | undefined {
	const kept = asRecord(conversation);
	return nonEmptyString(kept?.conversation) && Number.isSafeInteger(kept.seq) && Number(kept.seq) >= 1
		? { conversation: kept.conversation, seq: Number(kept.seq) }
		: undefined;
}

/** Whether the agent is still being given its message: no reason is recorded
 * yet, and the attempt can still end with nothing written. */
export function givingMessage(answered: unknown): boolean {
	const receipt = asRecord(answered);
	return (
		receipt?.state === "prompt_delivery_uncertain" &&
		asRecord(receipt.recovery)?.error_code == null &&
		!(Date.now() - Number(receipt.updatedAtMs) >= CUT_OFF_MS)
	);
}

/** Whether New is done with a start. In both cases the agent runs, or ran, and
 * the backend never sends its prompt again. With the message in its
 * conversation, all that is still open shows there: its question, the message
 * that waits, Resume. Without, only New holds it. */
export function startSettled(answer: StartAnswer): boolean {
	const state = asRecord(answer.receipt)?.state;
	return (
		state === "succeeded" ||
		(state === "prompt_delivery_uncertain" && keptNote(answer) !== undefined && !givingMessage(answer.receipt))
	);
}
