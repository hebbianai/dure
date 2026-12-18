// A failed request that the agent's backend itself explains (#1736): the
// app could not reach or start its backend before sending anything, or the
// backend runs an older Dure release than the request needs (#1724). Chat
// says which, never that the CLI installation is at fault.

import { useDureBackendAnsweredSince } from "@/lib/ipc/dureBackendAnswers";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { BackendStatus } from "@/lib/platform/backendStatus";

type BackendFailureCause = "unreachable" | "older";

/** Refused before anything was sent: the app's backend start failed (every
 * `backend_reconcile_*` code is one of its steps) or its request queue to the
 * backend did not move. A code that can also follow a written request, such
 * as `backend_transport_unavailable` or a recovery timeout, is not one. */
const UNREACHABLE: ReadonlySet<string> = new Set([
	"backend_transport_queue_timeout",
	"backend_transport_startup_unavailable",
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
	return UNREACHABLE.has(code) || code.startsWith("backend_reconcile_")
		? "unreachable"
		: undefined;
}

/** This computer's backend on an older Dure release than this app. */
export interface OlderBackend {
	/** Null when it did not report its release. */
	readonly version: string | null;
	readonly appVersion: string;
}

/** What this window knows of the backend since a failure. */
export interface BackendFailureContext {
	/** The backend answered a request after the failure. */
	readonly answeredSince: boolean;
	/** The backend runs an older release than this app, when the main
	 * window's release check knows it (#1136). */
	readonly older?: OlderBackend;
	/** The release it runs, once that is this app's or a newer one. */
	readonly current?: string;
}

/** This computer's backend as an older one, when its status says it runs a
 * release behind `appVersion`. */
export function olderBackend(
	local: BackendStatus | null,
	appVersion: string | undefined,
): OlderBackend | undefined {
	if (!local || !appVersion) return undefined;
	return local.kind === "behind" || local.kind === "outdated"
		? { version: local.version, appVersion }
		: undefined;
}

/** Over once a backend the app could not reach has answered a request since,
 * and nothing says it is older than this app. A backend too old for the
 * request keeps answering what it can, so no answer ends that failure; the
 * next attempt does. */
export function backendFailureOver(
	cause: BackendFailureCause,
	{ answeredSince, older }: BackendFailureContext,
): boolean {
	return cause === "unreachable" && answeredSince && !older;
}

/** The backend context of a failure at `sinceMs` on `profileId`, if any. */
export function useBackendFailureContext(
	profileId: string,
	sinceMs: number | undefined,
): BackendFailureContext {
	const answeredSince = useDureBackendAnsweredSince(profileId, sinceMs);
	const local = useBackendCompatibilityStore((state) =>
		state.localBackend?.profileId === profileId ? state.localBackend : null,
	);
	const appVersion = useBackendCompatibilityStore(
		(state) => state.compatibility?.backend?.packageVersion,
	);
	return {
		answeredSince,
		older: olderBackend(local, appVersion),
		current: local?.kind === "current" ? local.version : undefined,
	};
}
