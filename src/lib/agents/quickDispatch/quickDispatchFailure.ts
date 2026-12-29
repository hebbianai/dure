import { HostBackendUnavailableError } from "@/lib/agents/hostBackendFailure";
import { startStepFailure } from "@/lib/agents/startStepFailure";
import { startStepSentence } from "@/lib/agents/startStepWords";
import { currentLang, t } from "@/lib/i18n";
import { dureBackendReachFailure } from "@/lib/ipc/dureBackend";
import { hostToolsSentence } from "@/lib/ssh/hostToolsFailure";

/** The most specific machine code a spawn failure carries: the refused
 *  provider check, the backend stage's own error code
 *  when present, then the transport error's code, then the generic bucket.
 *  The journaled code is what the failure notice and any triage reads —
 *  "quick_dispatch_failed" alone hid the real cause for a full evening. */
export function quickDispatchFailureCode(cause: unknown): string {
	const reason = startStepFailure(cause)?.reasonCode;
	if (reason) return reason;
	if (typeof cause === "object" && cause !== null) {
		const { code, details } = cause as {
			code?: unknown;
			details?: { errorCode?: unknown };
		};
		if (typeof details?.errorCode === "string" && details.errorCode) return details.errorCode;
		if (typeof code === "string" && code) return code;
	}
	return "quick_dispatch_failed";
}

/** This computer's own backend can't be reached: it keeps no file here yet,
 *  that file is there and can't be read, or the app tried to bring it up or
 *  back and could not (`dure_backend_coordinator.rs`, whose steps are all
 *  `backend_reconcile_*`). */
const NO_BACKEND_HERE: ReadonlySet<unknown> = new Set([
	"backend_transport_profile_unavailable",
	"backend_transport_profile_unreadable",
	"backend_transport_recovery_timeout",
	"backend_transport_recovery_unavailable",
	"backend_transport_startup_unavailable",
]);
const isNoBackendHere = (code: unknown): boolean =>
	NO_BACKEND_HERE.has(code) || (typeof code === "string" && code.startsWith("backend_reconcile_"));

/** The codes of a failed start: its own, and those of the start's request and
 *  of the question afterwards what became of it. */
function startCodes(cause: unknown): { code?: unknown; applyCode?: unknown; statusCode?: unknown } {
	if (typeof cause !== "object" || cause === null) return {};
	const { code, details } = cause as { code?: unknown; details?: Record<string, unknown> };
	return { code, applyCode: details?.applyCode, statusCode: details?.statusCode };
}

/** Whether this computer's backend was still gone when last asked. The app
 *  has waited for its return by then, so the next try would only wait again. */
export function backendIsGoneHere(cause: unknown): boolean {
	const { code, statusCode } = startCodes(cause);
	return isNoBackendHere(statusCode ?? code);
}

/** What a person reads about a start that failed on `hostName` (null for this
 *  computer). */
export function quickDispatchFailureMessage(cause: unknown, hostName: string | null): string {
	const step = startStepFailure(cause);
	const message = cause instanceof Error ? cause.message : String(cause);
	const tools = hostToolsSentence(message);
	if (tools) return tools;
	// A provider's reason belongs to the report, never to the transport.
	const code = step?.errorCode ?? quickDispatchFailureCode(cause);
	const { statusCode, applyCode } = startCodes(cause);
	const last = statusCode ?? applyCode ?? code;
	// A transport timeout can also come from resolving the Host or previewing
	// the run, before there is a start to continue.
	if (
		last === "backend_request_deadline_exceeded" ||
		(applyCode === "backend_transport_timeout" && statusCode === undefined)
	)
		return t("agents.quickDispatch.startUnconfirmed");
	if (cause instanceof HostBackendUnavailableError) return message;
	if (isNoBackendHere(last)) return t("agents.quickDispatch.unreachableHere");
	if (dureBackendReachFailure({ code: last }) === "unreachable") {
		return hostName === null
			? t("agents.quickDispatch.unreachableHere")
			: t("agents.hostBackend.unreachable", { host: hostName, page: t("settings.nav.servers") });
	}
	if (step) return startStepSentence(step, hostName, t, currentLang());
	// Only a code came: it is for the details, not for the person.
	return message === code ? t("agents.startFailure.general") : message;
}
