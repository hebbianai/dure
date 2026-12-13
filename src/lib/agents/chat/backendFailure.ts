// A failed request that the agent's backend itself explains (#1736): the
// backend did not answer, or it runs an older Dure release than the request
// needs (#1724). Chat says which, never that the CLI installation is at
// fault, and treats the failure as over once the backend has answered since
// and nothing says it is older than this app.

import { useDureBackendAnsweredSince } from "@/lib/ipc/dureBackendAnswers";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { OlderBackendRelease } from "@/lib/platform/backendReleaseWatch";

type BackendFailureCause = "unanswered" | "older";

/** Refused before anything was sent, because the backend could not be
 * reached, or the app could not start or recover it. Every
 * `backend_reconcile_*` code is one of the app's start or recovery steps. */
const UNANSWERED: ReadonlySet<string> = new Set([
	"backend_busy",
	"backend_transport_queue_timeout",
	"backend_transport_recovery_timeout",
	"backend_transport_recovery_unavailable",
	"backend_transport_startup_unavailable",
	"backend_transport_unavailable",
]);

/** The backend answers, but predates the operation. */
const OLDER: ReadonlySet<string> = new Set([
	"backend_operation_unsupported",
	"backend_transport_capability_missing",
	"backend_transport_operation_unsupported",
	"backend_transport_profile_capability_missing",
]);

export function backendFailureCause(
	code: string,
): BackendFailureCause | undefined {
	if (OLDER.has(code)) return "older";
	return UNANSWERED.has(code) || code.startsWith("backend_reconcile_")
		? "unanswered"
		: undefined;
}

/** What this window knows of the backend since a failure. */
export interface BackendFailureContext {
	/** The backend answered a request after the failure. */
	readonly answeredSince: boolean;
	/** The backend runs an older release than this app, when the main
	 * window's release check knows it (#1136). */
	readonly older?: OlderBackendRelease;
}

/** A backend failure is over once the backend has answered since and is not
 * known to be older: an older backend keeps answering what it can, so its
 * answers alone do not end it. */
export function backendFailureOver({
	answeredSince,
	older,
}: BackendFailureContext): boolean {
	return answeredSince && !older;
}

/** The backend context of a failure at `sinceMs` on `profileId`, if any. */
export function useBackendFailureContext(
	profileId: string,
	sinceMs: number | undefined,
): BackendFailureContext {
	const answeredSince = useDureBackendAnsweredSince(profileId, sinceMs);
	const older = useBackendCompatibilityStore((state) =>
		state.olderBackends.find((backend) => backend.profileId === profileId),
	);
	return { answeredSince, older };
}
