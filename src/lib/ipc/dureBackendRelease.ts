import {
	createDureBackendRequester,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

// The Dure release a backend runs (#1133). A backend is updated on its own
// host, so it can run an older release than the computers that use it.

/** What a backend says about its release: `reported` with its version,
 * `unreported` when it predates the report, `unknown` when it could not be
 * asked. */
export type DureBackendReleaseObservation =
	| { readonly state: "reported"; readonly version: string }
	| { readonly state: "unreported" }
	| { readonly state: "unknown" };

const BACKEND_RELEASE_CAPABILITY = "backend.release.v1";
const RELEASE_VERSION =
	/^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;
const UNKNOWN: DureBackendReleaseObservation = Object.freeze({
	state: "unknown",
});

function releaseVersion(result: Record<string, unknown>): string | undefined {
	return Object.keys(result).length === 2 &&
		typeof result.version === "string" &&
		RELEASE_VERSION.test(result.version)
		? result.version
		: undefined;
}

/** Asks the backend at `authority` once; never throws.
 *
 * A profile records the capabilities its backend declared when it was added,
 * and a backend replaced by an update has a new generation the profile must be
 * added again for. So a profile without `backend.release.v1` points at a
 * backend from before the report, and the transport refuses the request
 * without contacting it. */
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
	try {
		const { result } = await request(
			"backend.release",
			{ schemaVersion: 1 },
			{ kind: "exact", authority },
		);
		const version = releaseVersion(result);
		return version ? { state: "reported", version } : UNKNOWN;
	} catch (error) {
		return dureBackendCapabilityMissing(error, BACKEND_RELEASE_CAPABILITY)
			? { state: "unreported" }
			: UNKNOWN;
	}
}
