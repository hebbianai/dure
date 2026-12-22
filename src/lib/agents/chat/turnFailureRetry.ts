/** At-most-once guards for retrying a failed Chat turn on transient provider
 * errors (#1230): resends only when the failure justifies `retry`, the store
 * kept the prompt, no provider progress occurred on the failed turn, and the
 * session is idle with nothing already queued or pending confirmation. */

import type { AgentChatTurnBlock } from "@/lib/agents/chat/agentChatProjection";
import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSettledSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";

function rowShowsProviderProgress(body: AgentTimelineItemBodyV1): boolean {
	switch (body.type) {
		case "message":
			return body.role === "assistant";
		case "tool":
		case "tool_input":
		case "plan":
		case "pending_answer":
		case "reasoning":
			return true;
		default:
			return false;
	}
}

/** The prompt to resend for a failed turn, or null when the turn cannot be
 * retried safely (non-transient failure, missing input, or evidence that the
 * provider already took the turn up). */
export function turnRetryInput(
	turn: Pick<
		AgentChatTurnBlock,
		"state" | "failure" | "rows" | "assistantMarkdown"
	>,
	latestFailure:
		| { readonly itemId: string; readonly userInput: string | null }
		| null
		| undefined,
): string | null {
	if (turn.state !== "failed" || !turn.failure) return null;
	if (!turn.failure.recoveries.includes("retry")) return null;
	if (!latestFailure || latestFailure.itemId !== turn.failure.itemId) {
		return null;
	}
	if (!latestFailure.userInput || latestFailure.userInput.trim().length === 0) {
		return null;
	}
	if (turn.assistantMarkdown.length > 0) return null;
	if (turn.rows.some((row) => rowShowsProviderProgress(row.timeline.item.body))) {
		return null;
	}
	return latestFailure.userInput;
}

/** Whether the session can accept a one-shot retry for `failureItemId` now. */
export function canSessionRetryFailedTurn(
	session: AgentChatSettledSnapshot,
	failureItemId: string,
	options: {
		readonly disabled?: boolean;
		readonly retriedFailureItemIds?: ReadonlySet<string>;
	} = {},
): boolean {
	if (options.disabled) return false;
	if (options.retriedFailureItemIds?.has(failureItemId)) return false;
	if (session.phase !== "ready" || session.reconnecting) return false;
	if (session.activeTurn || session.sending || session.retryTurnAvailable) {
		return false;
	}
	if (session.queuedMessages.length > 0) return false;
	if (currentProviderExit(session)) return false;
	return true;
}
