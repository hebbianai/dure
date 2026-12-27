import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";

/** Why a terminal agent's turn ended on an API error, as its provider's
 * adapter told the Host (hmux_session_protocol::AgentTurnFailure). */
const TERMINAL_TURN_FAILURES = ["usage_limit", "rate_limit", "provider_error"] as const;

export type TerminalTurnFailure = (typeof TERMINAL_TURN_FAILURES)[number];

/** The reason one Host record gives for its error. It rides only beside a
 * running `error`; one this client doesn't know is absent, a failure whose
 * reason nobody knows, and never invalidates the Host's semantic state. */
export function parseTerminalTurnFailure(
	runtime: Readonly<Record<string, unknown>>,
): TerminalTurnFailure | undefined {
	return runtime.lifecycle === "running" && runtime.attention === "error"
		? TERMINAL_TURN_FAILURES.find((reason) => reason === runtime.turnFailure)
		: undefined;
}

/** A terminal agent's failed turn as a Chat's: the Host's error episode
 * names it and says when it began. */
export function terminalTurnFailure(
	runtime:
		| {
				readonly attentionId?: string;
				readonly attentionSinceUnixMs?: number;
				readonly turnFailure?: TerminalTurnFailure;
		  }
		| undefined,
	/** Its backend found the limit that stopped a turn the Host gives no
	 * reason for, in the login's usage (`agent_recovery.waits`, #1925). */
	limitRead = false,
): LatestTurnFailure | undefined {
	const reason = runtime?.turnFailure ?? (limitRead ? "usage_limit" : undefined);
	if (!reason || !runtime?.attentionId || runtime.attentionSinceUnixMs === undefined) {
		return undefined;
	}
	return {
		itemId: runtime.attentionId,
		createdAtMs: runtime.attentionSinceUnixMs,
		reason,
	};
}
