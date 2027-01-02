import {
	createDureBackendRequester,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
	dureBackendGatewayNotFound,
	dureBackendNotPinned,
	dureBackendRefused,
	dureBackendReplaced,
	dureBackendUnreachable,
} from "@/lib/ipc/dureBackend";
import {
	type FailedJumpHost,
	failedJumpHostOf,
} from "@/lib/ipc/dureBackendJumpHost";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { asRecord } from "@/lib/payloadGuards";
import { safeSourcePlace } from "@/lib/platform/errorIncident";

// The Dure release a backend runs (#1133). A backend runs the release last
// activated on its host, so it can run an older release than the computers
// that use it.

/** A backend that can't change anything yet, because the older one it replaced
 * has not ended: since when, by this computer's clock, whether that is so long
 * that a person has to know, and the release of the older one when that is
 * known. */
interface BackendWaitForPrevious {
	readonly sinceMs: number;
	readonly long: boolean;
	readonly release: string | null;
}

/** One persistent background loop that keeps panicking past its longest retry
 * delay (#5641): its static loop name, sanitized crate-relative code location
 * when known, and the failure episode's start timestamp. */
export interface BackendFailingLoop {
	readonly loop: string;
	readonly place: string | null;
	readonly sinceMs: number | null;
}

/** What a backend says about its release: `reported` with its version,
 * `unreported` when it answers but predates the report, `unreachable` when
 * the app got no answer from it (`gatewayNotFound` when the server answered
 * and its login shell found no Dure gateway to run; with the jump host that
 * stopped the way there when one did, #2458), `replaced` when another
 * generation of it runs there now and the profile must be pinned again,
 * `notPinned` when the profile pins no host key, so nothing was asked (#2232),
 * `unknown` when its answer could not be read. */
export type DureBackendReleaseObservation =
	| {
			readonly state: "reported";
			readonly version: string;
			readonly waitsForPrevious?: BackendWaitForPrevious;
			readonly failingLoops?: readonly BackendFailingLoop[];
	  }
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
const LOOP_NAME = /^[a-z0-9_]{1,64}$/;
export const MAX_BACKEND_FAILING_LOOPS = 64;
/** Maximum valid ECMAScript Date epoch timestamp (ms). */
export const MAX_VALID_EPOCH_MS = 8_640_000_000_000_000;

/** A Dure release as backends report it: `MAJOR.MINOR.PATCH`. */
export const isBackendReleaseVersion = (value: unknown): value is string =>
	typeof value === "string" && RELEASE_VERSION.test(value);

/** Whether `value` is a syntactically valid backend loop identifier. */
export const isBackendLoopName = (value: unknown): value is string =>
	typeof value === "string" && LOOP_NAME.test(value);

/** Validated failing background loops from `backend.release` troubles. */
function parseBackendFailingLoops(
	value: unknown,
): readonly BackendFailingLoop[] {
	if (!Array.isArray(value)) return [];
	const seen = new Set<string>();
	const parsed: BackendFailingLoop[] = [];
	const scanLimit = Math.min(value.length, MAX_BACKEND_FAILING_LOOPS * 4);
	for (let index = 0; index < scanLimit && parsed.length < MAX_BACKEND_FAILING_LOOPS; index += 1) {
		const record = asRecord(value[index]);
		const loop = record?.loop;
		if (!isBackendLoopName(loop) || seen.has(loop)) {
			continue;
		}
		seen.add(loop);
		const rawSince = record?.sinceMs;
		const sinceMs =
			typeof rawSince === "number" &&
			Number.isSafeInteger(rawSince) &&
			rawSince > 0 &&
			rawSince <= MAX_VALID_EPOCH_MS
				? rawSince
				: null;
		parsed.push({
			loop,
			place: safeSourcePlace(record?.place),
			sinceMs,
		});
	}
	return parsed;
}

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

function waitForPrevious(
	result: Record<string, unknown>,
	nowMs: number,
): BackendWaitForPrevious | undefined {
	const wait = asRecord(result.waitsForPrevious);
	return wait &&
		Number.isSafeInteger(wait.waitedMs) &&
		Number(wait.waitedMs) >= 0
		? {
				sinceMs: nowMs - Number(wait.waitedMs),
				long: wait.long === true,
				release: isBackendReleaseVersion(wait.release) ? wait.release : null,
			}
		: undefined;
}

/** A request that failed: unreachable, replaced, refused for a profile that
 * pins no host key, or answered in a way not read here. */
export function failedReleaseObservation(
	error: unknown,
	status = false,
): DureBackendReleaseObservation {
	if (dureBackendNotPinned(error)) return NOT_PINNED;
	if (dureBackendGatewayNotFound(error)) return GATEWAY_NOT_FOUND;
	if (dureBackendUnreachable(error, status)) {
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
	const ask = (
		operation: "backend.release" | "backend.ping",
		body: Record<string, unknown> = {},
	) =>
		request(
			operation,
			{ schemaVersion: 1, ...body },
			{ kind: "exact", authority },
		);
	let late = false;
	try {
		const version = releaseVersion((await ask("backend.release")).result);
		if (!version) return UNKNOWN;
		// One from before the question refuses it, and then says nothing of it.
		const troubles = await ask("backend.release", {
			waitsForPrevious: true,
		}).then(
			({ result }) => {
				const waitsForPrevious = waitForPrevious(result, Date.now());
				const failingLoops = parseBackendFailingLoops(result.failingLoops);
				return {
					...(waitsForPrevious && { waitsForPrevious }),
					...(failingLoops.length > 0 && { failingLoops }),
				};
			},
			() => ({}),
		);
		return {
			state: "reported",
			version,
			...troubles,
		};
	} catch (error) {
		late = dureBackendRefused(error, "backend_transport_timeout");
		if (!late && !dureBackendCapabilityMissing(error, BACKEND_RELEASE_CAPABILITY))
			return failedReleaseObservation(error);
	}
	try {
		await ask("backend.ping");
		// A late report may still be available on the next check.
		return late ? UNKNOWN : { state: "unreported" };
	} catch (error) {
		return failedReleaseObservation(error, true);
	}
}
