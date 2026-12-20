import { HostBackendUnavailableError } from "@/lib/agents/hostBackendFailure";
import { t } from "@/lib/i18n";
import { dureBackendReachFailure } from "@/lib/ipc/dureBackend";

/** A backend's code for a home without room for Claude's chat runtime. */
const RUNTIME_NO_ROOM = "claude_conversation_runtime_no_room";
const ROOM_NUMBERS = /needs (\d{1,6}) MB in this host's home, and (\d{1,6}) MB is free/;
const CHANGED_FOLDER = /Delete the folder (\/.+) on this host and start the chat again/;

/** What a person reads for a backend's code whose detail is one English line,
 *  written by claude-runtime-provision.mjs: its sentence with the facts from
 *  that line, or null where the line says it in other words. */
const RUNTIME_SENTENCES: ReadonlyMap<string, (detail: string, host: string | null) => string | null> = new Map([
	[
		RUNTIME_NO_ROOM,
		(detail, host) => {
			const [, needed, free] = ROOM_NUMBERS.exec(detail) ?? [];
			if (needed === undefined || free === undefined) return null;
			return host === null
				? t("agents.quickDispatch.claudeRoomHere", { needed, free })
				: t("agents.quickDispatch.claudeRoom", { needed, free, host });
		},
	],
	[
		"claude_conversation_runtime_changed",
		(detail, host) => {
			const folder = CHANGED_FOLDER.exec(detail)?.[1];
			if (folder === undefined) return null;
			return host === null
				? t("agents.quickDispatch.claudeChangedHere", { folder })
				: t("agents.quickDispatch.claudeChanged", { folder, host });
		},
	],
]);

export const isRuntimeRoomRefusal = (code: string): boolean => code === RUNTIME_NO_ROOM;

/** The most specific machine code a spawn failure carries: the backend
 *  stage's own error code (e.g. `claude_conversation_host_attach_failed`)
 *  when present, then the transport error's code, then the generic bucket.
 *  The journaled code is what the failure notice and any triage reads —
 *  "quick_dispatch_failed" alone hid the real cause for a full evening. */
export function quickDispatchFailureCode(cause: unknown): string {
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

/** This computer's own backend isn't there: it keeps no file here yet, or the
 *  app tried to bring it up or back and could not
 *  (`dure_backend_coordinator.rs`, whose steps are all `backend_reconcile_*`). */
const NO_BACKEND_HERE: ReadonlySet<unknown> = new Set([
	"backend_transport_profile_unavailable",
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

/** Whether the backend gave no answer: to this request, or to the start and
 *  then to the question what became of it. Trying again goes on with a start
 *  that the backend may have begun. */
const gaveNoAnswer = (codes: readonly unknown[]): boolean =>
	codes.some((code) => dureBackendReachFailure({ code }) === "unreachable");

/** What a person reads about a start that failed on `hostName` (null for this
 *  computer). A home without room, or a changed program of Claude's, is said
 *  so in one sentence and nothing else. */
export function quickDispatchFailureMessage(cause: unknown, hostName: string | null): string {
	const message = cause instanceof Error ? cause.message : String(cause);
	// It names the Host and the way out already (hostBackendFailure.ts).
	if (cause instanceof HostBackendUnavailableError) return message;
	const code = quickDispatchFailureCode(cause);
	const codes = Object.values(startCodes(cause));
	if (codes.some(isNoBackendHere)) return t("agents.quickDispatch.unreachableHere");
	if (gaveNoAnswer(codes)) {
		return hostName === null
			? t("agents.quickDispatch.unreachableHere")
			: t("agents.hostBackend.unreachable", { host: hostName });
	}
	const sentence = RUNTIME_SENTENCES.get(code);
	const detail = (cause as { details?: { detail?: unknown } }).details?.detail;
	if (sentence === undefined || typeof detail !== "string") return message;
	return sentence(detail, hostName) ?? detail;
}
