import { t } from "@/lib/i18n";
import { sessionExitReason } from "../../../../cli/lib/contracts/agent-session-exit.mjs";

/** Presentation policy for standalone lifecycle rows. The quiet-normal rule:
 * expected transitions are not announced — a ready session shows itself by
 * accepting input, a clean exit needs no payload — while failures and
 * abnormal exits stay visible. Raw provider detail (e.g. the exit-status
 * JSON) is humanized instead of leaking into the transcript. */
export type LifecycleRowPresentation =
	| { kind: "hidden" }
	| { kind: "notice"; detail: string | null; failed: boolean };

const HIDDEN_STATES = new Set([
	// The composer becoming available already says this.
	"session_ready",
	// Turn transitions are presented by turn projection (footers); a stray
	// unmatched row is bookkeeping, not conversation.
	"turn_started",
	"turn_completed",
	"turn_canceled",
]);

/** The reasons a session ended that the backend gives words for. */
const SESSION_EXIT_COPY = new Map<string, string>([
	// Three new runtimes in a row failed to start (#3099).
	["runtime_start_failed", "agents.chat.sessionStartsFailed"],
]);

/** How a session ended, as the transcript and the composer's exit strip
 * both say it: a reason the backend gives words for reads as them, and any
 * other stays verbatim so an operator never loses the one fact they need. */
export function sessionExitDetail(reason: string): string {
	const copy = SESSION_EXIT_COPY.get(reason);
	return copy ? t(copy) : reason;
}

export function presentLifecycleRow(
	state: string,
	detail: string | null,
): LifecycleRowPresentation {
	if (HIDDEN_STATES.has(state)) return { kind: "hidden" };
	if (state === "session_exited") {
		// A clean exit is the norm and says nothing the reader must act on;
		// only an abnormal status keeps the row.
		const humanized = sessionExitReason(detail);
		if (humanized === null) return { kind: "hidden" };
		return {
			kind: "notice",
			detail: sessionExitDetail(humanized),
			failed: false,
		};
	}
	if (state === "session_failed" || state === "turn_failed") {
		return { kind: "notice", detail, failed: true };
	}
	// Unknown states stay visible — failing loudly beats hiding a new signal.
	return { kind: "notice", detail, failed: false };
}
