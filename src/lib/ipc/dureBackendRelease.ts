import {
	createDureBackendRequester,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
	dureBackendGatewayNotFound,
	dureBackendNotPinned,
	dureBackendReplaced,
	dureBackendUnreachable,
} from "@/lib/ipc/dureBackend";
import {
	type FailedJumpHost,
	failedJumpHostOf,
} from "@/lib/ipc/dureBackendJumpHost";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

// The Dure release a backend runs (#1133). A backend runs the release last
// activated on its host, so it can run an older release than the computers
// that use it.

/** What a backend says about its release: `reported` with its version,
 * `unreported` when it answers but predates the report, `unreachable` when
 * the app got no answer from it (`gatewayNotFound` when the server answered
 * and its login shell found no Dure gateway to run; with the jump host that
 * stopped the way there when one did, #2458), `replaced` when another
 * generation of it runs there now and the profile must be pinned again,
 * `notPinned` when the profile pins no host key, so nothing was asked (#2232),
 * `unknown` when its answer could not be read. */
export type DureBackendReleaseObservation =
	| { readonly state: "reported"; readonly version: string }
	| { readonly state: "unreported" }
	| {
			readonly state: "unreachable";
			readonly gatewayNotFound?: true;
			readonly jumpHost?: FailedJumpHost;
	  }
	| { readonly state: "replaced" }
	| { readonly state: "notPinned" }
	| { readonly state: "unknown" };

const BACKEND_RELEASE_CAPABILITY = "backend.release.v1";
const RELEASE_VERSION =
	/^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;

/** A Dure release as backends report it: `MAJOR.MINOR.PATCH`. */
export const isBackendReleaseVersion = (value: unknown): value is string =>
	typeof value === "string" && RELEASE_VERSION.test(value);

const UNKNOWN: DureBackendReleaseObservation = Object.freeze({
	state: "unknown",
});
const GATEWAY_NOT_FOUND: DureBackendReleaseObservation = Object.freeze({
	state: "unreachable",
	gatewayNotFound: true,
});
const REPLACED: DureBackendReleaseObservation = Object.freeze({
	state: "replaced",
});
const NOT_PINNED: DureBackendReleaseObservation = Object.freeze({
	state: "notPinned",
});

function releaseVersion(result: Record<string, unknown>): string | undefined {
	return Object.keys(result).length === 2 &&
		isBackendReleaseVersion(result.version)
		? result.version
		: undefined;
}

/** A request that failed: unreachable, replaced, refused for a profile that
 * pins no host key, or answered in a way not read here. */
export function failedReleaseObservation(
	error: unknown,
): DureBackendReleaseObservation {
	if (dureBackendNotPinned(error)) return NOT_PINNED;
	if (dureBackendGatewayNotFound(error)) return GATEWAY_NOT_FOUND;
	if (dureBackendUnreachable(error)) {
		const jumpHost = failedJumpHostOf(error);
		return { state: "unreachable", ...(jumpHost && { jumpHost }) };
	}
	return dureBackendReplaced(error) ? REPLACED : UNKNOWN;
}

/** Asks the backend at `authority` once; never throws.
 *
 * A profile records the capabilities its backend declared when it was added,
 * and a backend replaced by an update has a new generation the profile must be
 * added again for. So a profile without `backend.release.v1` points at a
 * backend from before the report, and the transport refuses the request
 * without contacting it; `backend.ping`, which every backend answers, then
 * tells whether it can be reached. */
export async function observeDureBackendRelease(
	authority: DureBackendRouteAuthorityV1,
	invokeCommand?: DureBackendInvoke,
): Promise<DureBackendReleaseObservation> {
	const request = createDureBackendRequester({
		profileId: authority.profileId,
		invokeCommand,
		invalidResponseCode: "backend_release_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "backend_release_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "backend_release_request_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const ask = (operation: "backend.release" | "backend.ping") =>
		request(operation, { schemaVersion: 1 }, { kind: "exact", authority });
	try {
		const version = releaseVersion((await ask("backend.release")).result);
		return version ? { state: "reported", version } : UNKNOWN;
	} catch (error) {
		if (!dureBackendCapabilityMissing(error, BACKEND_RELEASE_CAPABILITY))
			return failedReleaseObservation(error);
	}
	try {
		await ask("backend.ping");
		return { state: "unreported" };
	} catch (error) {
		return failedReleaseObservation(error);
	}
}
