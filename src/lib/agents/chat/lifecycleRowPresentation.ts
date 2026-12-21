import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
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

/** How long a backend starts nothing for a session whose new runtimes
 * kept failing to start (the control plane's `FAILED_STARTS_HOLD`). Its
 * `session_exited` row is written as the hold begins. */
const STARTS_FAILED_HOLD_MS = 30 * 60 * 1000;

/** Until when the backend starts nothing for a session that ended at
 * `atMs` for `reason`, or undefined when it holds nothing (#3099). */
export function sessionHeldUntil(
	reason: string | null,
	atMs: number,
): number | undefined {
	return reason === "runtime_start_failed"
		? atMs + STARTS_FAILED_HOLD_MS
		: undefined;
}

/** How a session ended, as the transcript and the composer's exit strip
 * both say it: a held session says until when, and any other reason stays
 * verbatim so an operator never loses the one fact they need. */
export function sessionExitDetail(
	reason: string,
	heldUntilMs: number | undefined,
): string {
	return heldUntilMs === undefined
		? reason
		: t("agents.chat.sessionStartsFailed", {
				time: clockTimeLabel(heldUntilMs, currentLang()),
			});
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
		return { kind: "notice", detail: humanized, failed: false };
	}
	if (state === "session_failed" || state === "turn_failed") {
		return { kind: "notice", detail, failed: true };
	}
	// Unknown states stay visible — failing loudly beats hiding a new signal.
	return { kind: "notice", detail, failed: false };
}
