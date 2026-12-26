import { currentLang, t } from "@/lib/i18n";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import {
	parkedLaunchReason,
	sessionExitCopy,
	sessionExitReason,
} from "../../../../cli/lib/contracts/agent-session-exit.mjs";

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

/** Use the provider's diagnosis when it gave one. A bare runtime code
 * conveys only that the provider did not start. */
export function restartDetail(reason: string | null | undefined) {
	const restart = parkedLaunchReason(reason);
	if (!restart) return undefined;
	return restart.detail
		? t("agents.chat.restartRefused", {
				provider: restart.provider,
				reason: restart.detail,
			})
		: t("agents.chat.runtimeRepair.startCause");
}

/** The same explanation in the composer and the timeline. */
export function sessionExitDetail(
	reason: string,
	heldUntilMs: number | undefined,
): string {
	if (heldUntilMs !== undefined) {
		return t("agents.chat.sessionStartsFailed", {
			time: clockTimeLabel(heldUntilMs, currentLang()),
		});
	}
	const copy = sessionExitCopy(reason);
	return copy ? t(`agents.chat.sessionExit.${copy}`) : (restartDetail(reason) ?? reason);
}

/** Keep the original reason selectable. A process status already says it all. */
export function sessionExitNotice(reason: string, heldUntilMs: number | undefined) {
	const cause = sessionExitDetail(reason, heldUntilMs);
	return cause === reason ? { detail: reason } : { detail: reason, cause };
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
