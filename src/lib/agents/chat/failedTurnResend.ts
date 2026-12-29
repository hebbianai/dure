import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import type { AgentChatSessionPort } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { firstId, showInputOnce } from "../../../../cli/lib/contracts/agent-input-shown-once.mjs";
import { isDeletedMessage } from "./deletedMessage";
import { turnFailureCause } from "./turnFailureCause";
import { presentTurnFailure } from "./turnFailureReason";
import { isDeliveryUnconfirmedRow } from "./unconfirmedDelivery";
import { singleMessage, unconfirmedResends } from "./unconfirmedResend";

/** Whether a message with `hasContent` could be sent now, as the composer's own
 * Send would be. `held` is what the caller alone knows holds it back. */
export function canSendNow(
	session: AgentChatSettledSnapshot,
	held: boolean,
	hasContent = true,
): boolean {
	return (
		!session.reconnecting &&
		chatComposerGate({
			disabled: held,
			draftMoving: false,
			replacing: false,
			switching: false,
			submitting: false,
			sessionReady: session.phase === "ready",
			sessionSending: session.sending,
			unconfirmedSend: session.retryTurnAvailable,
			hasContent,
		}).send.kind === "ready"
	);
}

/** Whether the session can send its latest failed turn's message again, at
 * the person's press: the store kept that message, this failure's was not
 * sent again yet, nothing runs or waits in the conversation, and the
 * composer's own Send would be open. `held` is what the caller alone knows
 * holds it back: the surface closes its composer, or the failed turn left an
 * answer it was still writing (`liveText`). */
export function canResendFailedTurn(
	session: AgentChatSettledSnapshot,
	held = false,
): boolean {
	return (
		failureUnanswered(session) &&
		canSendNow(session, held, Boolean(singleMessage(session.page?.latestFailure?.userInput)?.trim()))
	);
}

/** Whether the latest failed turn was not answered yet, and nothing runs or
 * waits in the conversation. */
function failureUnanswered(session: AgentChatSettledSnapshot): boolean {
	const failure = session.page?.latestFailure;
	return (
		Boolean(failure) &&
		failure?.itemId !== session.resentFailureItemId &&
		!session.activeTurn &&
		session.queuedMessages.length === 0
	);
}

/** The message that began the latest failed turn, where its failure would
 * offer to try the turn again and has nothing to send: the store kept no
 * message of that turn (#5119), and the page shows one as deleted
 * (`isDeletedMessage`), the message that began the turn or one under its
 * turn ID, as the store reads a turn's messages. The surface says so where
 * that button would stand. None in every other case, also once the failure
 * was answered. */
export function failedTurnHeldDeleted(session: AgentChatSettledSnapshot): string | undefined {
	const { page } = session;
	const failure = page?.latestFailure;
	if (!page || !failure || !failureUnanswered(session) || failure.userInput?.trim()) return undefined;
	const at = page.rows.findIndex(({ item }) => item.itemId === failure.itemId);
	const failed = page.rows[at]?.item;
	const began = failed?.clientMessageId;
	if (!failed || !began) return undefined;
	const said = presentTurnFailure(failure.reason, turnFailureCause(page.rows, began));
	if (!said.recoveries.includes("retry")) return undefined;
	const held = page.rows.slice(0, at).some(
		({ item }) =>
			isDeletedMessage(item.body) &&
			(item.clientMessageId === began || (failed.turnId !== null && item.turnId === failed.turnId)),
	);
	return held ? began : undefined;
}

/** Whether the session can tell its agent to go on from the latest failed
 * turn (#4550), also from an answer the failure cut off. A conversation too
 * long for its model would stop at once again, and a cloud's failure says
 * what to do there first. */
export function canGoOnFromFailedTurn(session: AgentChatSettledSnapshot, held = false): boolean {
	return (
		failureUnanswered(session) &&
		session.page?.place?.kind !== "cloud" &&
		session.page?.latestFailure?.reason !== "context_window_exceeded" &&
		canSendNow(session, held)
	);
}

/** Sends the latest failed turn's message again as the composer's send does
 * (`singleMessage`), or `goOn` in its place. The session records it before it sends, for every
 * surface of the window that shows the failure, so a second press sends
 * nothing. */
export async function resendFailedTurn(
	session: AgentChatSessionPort,
	goOn?: string,
): Promise<void> {
	const snapshot = session.snapshot();
	const { page } = snapshot;
	const failure = page?.latestFailure;
	const message = goOn ?? singleMessage(failure?.userInput);
	if (!page || !failure || !message) return;
	if (goOn === undefined ? !canResendFailedTurn(snapshot, page.liveText.length > 0) : !canGoOnFromFailedTurn(snapshot)) return;
	session.update({ resentFailureItemId: failure.itemId });
	await session.send(message, (_input, error) => {
		// Nothing was sent or retained: the failure offers it again.
		session.update({
			resentFailureItemId: undefined,
			actionError: agentChatErrorMessage(error),
		});
	});
}

const NO_RESENDS = unconfirmedResends([], { cloud: false, held: true, queued: [] });

/** A running turn can take a new input or queue it. An unrelated queued
 * input needn't block it: deliver_input preserves the queue's order. */
export function unconfirmedToSendAgain(session: AgentChatSettledSnapshot, held = false) {
	const { page, queuedMessages } = session;
	// Most transcripts have no such row. Do not project the whole journal
	// again on each update of the running turn.
	if (!page?.rows.some(isDeliveryUnconfirmedRow)) return NO_RESENDS;
	// A queued cut notice can hold several messages under just the first
	// one's ID. Its preview cannot tell which, until the notice runs.
	const fallback = queuedMessages.some(({ clientMessageId }) => firstId(clientMessageId) !== undefined);
	const { rows } = showInputOnce(page.rows, queuedMessages);
	return unconfirmedResends(rows, {
		cloud: page.place?.kind === "cloud",
		held: fallback || session.queuedMoreAfter != null || !canSendNow(session, held),
		queued: queuedMessages,
		refusals: session.refusedResends,
	});
}

/** Recheck the chosen message on the session's current page. Stale reads
 * and simultaneous presses use the same turn and message IDs. Only a
 * definite provider refusal consumes the ID without delivering the input. */
export async function sendUnconfirmedAgain(
	session: AgentChatSessionPort,
	clientMessageId: string,
): Promise<void> {
	const snapshot = session.snapshot();
	const again = unconfirmedToSendAgain(snapshot).available.get(clientMessageId);
	if (!again) return;
	await session.send(again.message, (_input, error) => {
		const actionError = agentChatErrorMessage(error);
		if (dureBackendRefused(error, "agent_conversation_provider_failed")) {
			const refusedResends = new Map(snapshot.refusedResends);
			refusedResends.set(clientMessageId, (refusedResends.get(clientMessageId) ?? 0) + 1);
			session.update({ actionError, refusedResends });
		} else session.update({ actionError });
	}, again);
}
