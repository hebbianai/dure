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

interface LimitedRuntime {
	readonly lifecycle?: string;
	readonly terminalEpoch?: string;
	readonly attention?: string;
	readonly attentionId?: string;
	readonly inputReason?: string;
}

/** Whether a limit can be what `runtime` waits on: a failed turn, or a dialog
 * the program shows by itself, as Claude's own limit dialog is (#4592). */
function canStandAtLimit(runtime: LimitedRuntime | undefined): boolean {
	return (
		runtime?.attention === "error" ||
		(runtime?.attention === "input_required" && runtime.inputReason === "terminal_dialog")
	);
}

/** A terminal agent's failed turn as a Chat's: the Host's error episode
 * names it and says when it began. Where the Host has no reason (an error of
 * agy's, #1925, or Claude's own limit dialog, #4592), the backend's
 * `limitsReached` names that same episode as a usage limit. */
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
	const reason =
		runtime?.turnFailure ??
		(canStandAtLimit(runtime) && matchedLimitReached(runtime, limitReached) ? "usage_limit" : undefined);
	if (!reason || !runtime?.attentionId || runtime.attentionSinceUnixMs === undefined) {
		return undefined;
	}
	return {
		itemId: runtime.attentionId,
		createdAtMs: runtime.attentionSinceUnixMs,
		reason,
	};
}

/** The usage limit whose reset recovery waits for at the stop `runtime` shows
 * (#4621): its backend lists that wait, and not the limit. */
export function waitedLimitFailure(runtime: Parameters<typeof terminalTurnFailure>[0]): LatestTurnFailure | undefined {
	const { terminalEpoch, attentionId } = runtime ?? {};
	return terminalEpoch === undefined || attentionId === undefined
		? undefined
		: terminalTurnFailure(runtime, { terminalEpoch, attentionId });
}

/** When the usage limit `runtime` stands at resets, while the backend lists
 * that very episode and the reset is ahead of `nowMs`: what a phone's row
 * says of it (#4708). Only in a `displayState` that waits on the person: one
 * that recovery moves or continues says that instead, and the reading of a
 * session the desktop lost sight of stays in the store. The hub's own rows go by the same rule
 * (`Shows::at_limit` in `crates/dure-app/phone-hub/src/row_state.rs`). */
export function matchedLimitResetMs(
	displayState: string | undefined,
	runtime: LimitedRuntime | undefined,
	limitReached: Pick<RecoveryLimitReached, "terminalEpoch" | "attentionId" | "resetsAtMs"> | undefined,
	nowMs: number,
): number | undefined {
	const waits = displayState === "error" || displayState === "limit" || displayState === "input";
	const resetsAtMs = waits && canStandAtLimit(runtime)
		? matchedLimitReached(runtime, limitReached)?.resetsAtMs
		: undefined;
	return resetsAtMs !== undefined && resetsAtMs > nowMs ? resetsAtMs : undefined;
}
