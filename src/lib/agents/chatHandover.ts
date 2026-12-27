import { nonEmptyString } from "@/lib/payloadGuards";
import type { NativeAgentViewV1, PendingChatHandoverV1 } from "@/types";

export type { NativeAgentViewV1, PendingChatHandoverV1 } from "@/types";

/** The View control's moves for one Agent: show its terminal or its
 * Conversation, or move it into Chat. A pane runs them in its own window
 * (`localNativeAgentViewPort`); the large window sends the same moves to the
 * window that owns the source pane, so both surfaces change one runtime. */
export interface NativeAgentViewPort {
	setView(view: NativeAgentViewV1): Promise<void>;
	requestChat(): Promise<ChatMoveOutcome>;
	applyChatNow(): Promise<void>;
	cancelChat(): Promise<void>;
}

/** What asking for the move into Chat came to: the agent moved, its backend
 * keeps the move for the agent's rest, or the agent is busy and its backend
 * keeps no move, so nothing waits. */
export type ChatMoveOutcome = "completed" | "scheduled" | "busy";

/** The move into Chat as the View control shows it while it waits for the
 * agent's rest. One with a `cause` ended without applying. */
export interface WaitingChatMove {
	readonly cause?: string;
	/** Nothing runs, and the agent has prompts it scheduled for later. They
	 * hold a move that waits, and a move into Chat made now ends them, so
	 * only its person decides that. */
	readonly scheduled?: true;
}

export function normalizeNativeAgentView(
	value: unknown,
): NativeAgentViewV1 | undefined {
	return value === "terminal" || value === "conversation" ? value : undefined;
}

/** A move into Chat this app kept itself before its backend did (#3902). It
 * is read only to hand it to the agent's backend once, at the first start
 * after the update. */
export function normalizePendingChatHandover(
	value: unknown,
): PendingChatHandoverV1 | undefined {
	if (!value || typeof value !== "object" || Array.isArray(value)) {
		return undefined;
	}
	const intent = value as Partial<PendingChatHandoverV1>;
	const nullableString = (candidate: unknown) =>
		candidate === null || nonEmptyString(candidate);
	if (
		intent.schemaVersion !== 1 ||
		!nonEmptyString(intent.requestId) ||
		typeof intent.requestedAtMs !== "number" ||
		!Number.isFinite(intent.requestedAtMs) ||
		intent.requestedAtMs < 0 ||
		!nonEmptyString(intent.baselineSessionId) ||
		!nullableString(intent.baselineTerminalEpoch) ||
		!nullableString(intent.baselineRuntimeRevision) ||
		!(intent.lastError === undefined || nonEmptyString(intent.lastError))
	) {
		return undefined;
	}
	return {
		schemaVersion: 1,
		requestId: intent.requestId,
		requestedAtMs: intent.requestedAtMs,
		baselineSessionId: intent.baselineSessionId,
		baselineTerminalEpoch: intent.baselineTerminalEpoch ?? null,
		baselineRuntimeRevision: intent.baselineRuntimeRevision ?? null,
		...(intent.lastError === undefined ? {} : { lastError: intent.lastError }),
	};
}
