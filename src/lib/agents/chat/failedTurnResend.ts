import {
	cutNoticeMessages,
	openWorkMessage,
	withoutCutNotice,
} from "@/lib/agents/attachmentPrompt";
import { agentChatErrorMessage } from "@/lib/agents/chat/agentChatConnectionError";
import type { AgentChatSessionPort } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { chatComposerGate } from "@/lib/agents/chat/chatComposerGate";
import { parseSlashCommandDraft } from "@/lib/agents/chat/slashCommands";
import {
	isDeliveryUnconfirmedRow,
	isPersonMessageRow,
} from "@/lib/agents/chat/unconfirmedDelivery";
import { splitDureSendHeader } from "@/lib/agents/dureSendHeader";

/** The message a failed turn held, as its person sent it: their own words,
 * where Dure had given them to the agent inside its notice of a cut turn.
 * Undefined where that notice gave more than one message: they were sent
 * apart, each with what Dure wrote around it, and are not sent again as
 * one. */
function failedMessage(userInput: string | null | undefined): string | undefined {
	if (!userInput) return undefined;
	const messages = cutNoticeMessages(userInput);
	return messages.length === 1 ? messages[0] : undefined;
}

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
		canSendNow(session, held, Boolean(failedMessage(session.page?.latestFailure?.userInput)?.trim()))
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
 * (`failedMessage`), or `goOn` in its place. The session records it before it sends, for every
 * surface of the window that shows the failure, so a second press sends
 * nothing. */
export async function resendFailedTurn(
	session: AgentChatSessionPort,
	goOn?: string,
): Promise<void> {
	const snapshot = session.snapshot();
	const { page } = snapshot;
	const failure = page?.latestFailure;
	const message = goOn ?? failedMessage(failure?.userInput);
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

/** A person's own message whose delivery Dure could not confirm (#4301), as
 * they wrote it, to send again as a new one. None for a message another
 * agent sent with `dure send`, which is its sender's to send again; none for
 * a provider command, which `dure send` gives without its sender's line;
 * none for one written in Work, which Work sends under its own identity; and
 * none where one notice of Dure's gave several messages (`failedMessage`). */
function unconfirmedMessage(markdown: string): string | undefined {
	if (splitDureSendHeader(withoutCutNotice(markdown))) return undefined;
	if (parseSlashCommandDraft(markdown) || openWorkMessage(markdown)) {
		return undefined;
	}
	const message = failedMessage(markdown);
	return message?.trim() ? message : undefined;
}

/** The message whose delivery Dure could not confirm that the session can
 * send again as a new one, at the person's press: the newest message the
 * page holds, a person's own (`unconfirmedMessage`), not sent again yet,
 * while nothing waits in the conversation and the composer's own Send would
 * be open. A running turn does not hold it back: the message joins it or
 * waits, as one typed now would. None in a cloud, as for the composer's own
 * Retry: its cloud may hold a message this conversation does not show.
 * `held` is what the caller alone knows holds it back: the surface closes
 * its composer. */
export function unconfirmedToSendAgain(
	session: AgentChatSettledSnapshot,
	held = false,
): { clientMessageId: string; message: string } | undefined {
	const { page } = session;
	if (!page || page.place?.kind === "cloud") return undefined;
	if (session.queuedMessages.length > 0 || !canSendNow(session, held)) {
		return undefined;
	}
	// Dure's word follows its message: back from the end to the newest message.
	const unconfirmed = new Set<string>();
	for (let at = page.rows.length - 1; at >= 0; at -= 1) {
		const row = page.rows[at]!;
		const { clientMessageId, body } = row.item;
		// Past a gap the provider's own history can show a newer message.
		if (body.type === "history_boundary") return undefined;
		if (isDeliveryUnconfirmedRow(row)) unconfirmed.add(clientMessageId ?? "");
		if (!isPersonMessageRow(row) || body.type !== "message") continue;
		if (!clientMessageId || !unconfirmed.has(clientMessageId)) return undefined;
		if (clientMessageId === session.sentAgainMessageId) return undefined;
		const message = unconfirmedMessage(body.markdown);
		return message === undefined ? undefined : { clientMessageId, message };
	}
	return undefined;
}

/** Sends that message again as a new one, as the composer's send does, when
 * it is still the message `clientMessageId` the press was under. The session
 * records it before it sends, for every surface of the window that shows the
 * message, so a second press sends nothing: also after the send, until a
 * read shows the new message. */
export async function sendUnconfirmedAgain(
	session: AgentChatSessionPort,
	clientMessageId: string,
): Promise<void> {
	const again = unconfirmedToSendAgain(session.snapshot());
	if (again?.clientMessageId !== clientMessageId) return;
	session.update({ sentAgainMessageId: again.clientMessageId });
	await session.send(again.message, (_input, error) => {
		// Nothing was sent or retained: the line offers it again.
		session.update({
			sentAgainMessageId: undefined,
			actionError: agentChatErrorMessage(error),
		});
	});
}
