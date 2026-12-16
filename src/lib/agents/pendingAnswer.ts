/** Where one answer from a chat stands, for the approval or question the Host
 * names (`attentionId`), shared by the desktop and phone chats. The Host
 * refuses a second answer anyway; the chat keeps one so its card can say why
 * an answer did not land, and leave once one did.
 * This module imports nothing, so the phone's build can share it. */

/** Where one answer from this chat stands, for the request it names. */
export interface PendingAnswerState {
	readonly attentionId: string;
	readonly state: "sending" | "sent" | "failed";
}

/** The card of `pending` shows until this chat's answer to it reached the
 * terminal; the Host then moves on to the next state on its own. */
export function pendingRequestShown<T extends { readonly attentionId: string }>(
	pending: T | undefined,
	answer: PendingAnswerState | undefined,
): pending is T {
	return (
		pending !== undefined &&
		!(answer?.attentionId === pending.attentionId && answer.state === "sent")
	);
}
