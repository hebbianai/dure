import type { RecoveryLimitReached } from "@/lib/agents/accountRecoveryContract";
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

/** Returns `limitReached` only when it names the exact Host episode `runtime`
 * currently stands at (`terminalEpoch` and `attentionId`), so a stale limit
 * from an earlier turn or account never leaks onto a newer episode (#4592). */
export function matchedLimitReached<
	T extends Pick<RecoveryLimitReached, "terminalEpoch" | "attentionId">,
>(
	runtime:
		| {
				readonly lifecycle?: string;
				readonly terminalEpoch?: string;
				readonly attentionId?: string;
		  }
		| undefined,
	limitReached: T | undefined,
): T | undefined {
	return limitReached &&
		runtime?.lifecycle === "running" &&
		runtime.terminalEpoch !== undefined &&
		runtime.attentionId !== undefined &&
		runtime.terminalEpoch === limitReached.terminalEpoch &&
		runtime.attentionId === limitReached.attentionId
		? limitReached
		: undefined;
}

/** A terminal agent's failed turn as a Chat's: the Host's error episode
 * names it and says when it began. Where no hook ended the turn (Claude's
 * own limit dialog, #4592), the backend's `limitsReached` reading names the
 * same open dialog episode as a usage limit. */
export function terminalTurnFailure(
	runtime:
		| {
				readonly lifecycle?: string;
				readonly terminalEpoch?: string;
				readonly attention?: string;
				readonly attentionId?: string;
				readonly attentionSinceUnixMs?: number;
				readonly inputReason?: string;
				readonly turnFailure?: TerminalTurnFailure;
		  }
		| undefined,
	limitReached?: Pick<RecoveryLimitReached, "terminalEpoch" | "attentionId">,
): LatestTurnFailure | undefined {
	if (!runtime?.attentionId || runtime.attentionSinceUnixMs === undefined) {
		return undefined;
	}
	if (runtime.turnFailure) {
		return {
			itemId: runtime.attentionId,
			createdAtMs: runtime.attentionSinceUnixMs,
			reason: runtime.turnFailure,
		};
	}
	if (
		matchedLimitReached(runtime, limitReached) &&
		runtime.attention === "input_required" &&
		runtime.inputReason === "terminal_dialog"
	) {
		return {
			itemId: runtime.attentionId,
			createdAtMs: runtime.attentionSinceUnixMs,
			reason: "usage_limit",
		};
	}
	return undefined;
}
