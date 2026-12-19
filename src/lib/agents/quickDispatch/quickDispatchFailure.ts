import { t } from "@/lib/i18n";

/** A backend's code for a home without room for Claude's chat runtime. Its
 *  detail is one English line with the numbers, written by
 *  claude-runtime-provision.mjs. */
const RUNTIME_NO_ROOM = "claude_conversation_runtime_no_room";
const ROOM_NUMBERS = /needs (\d{1,6}) MB in this host's home, and (\d{1,6}) MB is free/;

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

/** The codes of a backend that gave no answer, after every try. A start that is
 *  tried again goes on with the one the backend may have begun. */
const NO_ANSWER = new Set([
	"agent_run_outcome_unknown",
	"agent_run_transport_failed",
	"backend_transport_eof",
	"backend_transport_queue_timeout",
	"backend_transport_ssh_failed",
	"backend_transport_ssh_route_failed",
	"backend_transport_ssh_unavailable",
	"backend_transport_timeout",
	"backend_transport_unavailable",
]);

/** What a person reads about a start that failed on `hostName` (null for this
 *  computer). A home without room is said so in numbers and nothing else. */
export function quickDispatchFailureMessage(cause: unknown, hostName: string | null): string {
	const message = cause instanceof Error ? cause.message : String(cause);
	const code = quickDispatchFailureCode(cause);
	if (NO_ANSWER.has(code)) {
		return hostName === null
			? t("agents.quickDispatch.unreachableHere")
			: t("agents.quickDispatch.unreachable", { host: hostName });
	}
	if (!isRuntimeRoomRefusal(code)) return message;
	const detail = (cause as { details?: { detail?: unknown } }).details?.detail;
	if (typeof detail !== "string") return message;
	const [, needed, free] = ROOM_NUMBERS.exec(detail) ?? [];
	if (needed === undefined || free === undefined) return detail;
	return hostName === null
		? t("agents.quickDispatch.claudeRoomHere", { needed, free })
		: t("agents.quickDispatch.claudeRoom", { needed, free, host: hostName });
}
