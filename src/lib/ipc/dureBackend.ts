import { privateFindings } from "../../../cli/lib/contracts/start-place.mjs";
import { firstSetupLogin } from "../../../cli/lib/contracts/account-preparation-check.mjs";
import { notePageRead } from "@/lib/workspace/performance/pageWork";
import { invoke } from "@tauri-apps/api/core";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { t } from "@/lib/i18n";
import { dureBackendAnswers } from "@/lib/ipc/dureBackendAnswers";
import {
	detailsWithoutJumpHost,
	failedJumpHostIn,
} from "@/lib/ipc/dureBackendJumpHost";
import {
	type DureBackendRouteAuthorityV1,
	exactDureBackendRoute,
	parseDureBackendRouteAuthority,
	sameDureBackendRouteAuthority,
	selectedDureBackendRoute,
} from "@/lib/ipc/dureBackendRoute";
import { asRecord as record } from "@/lib/payloadGuards";
import type operations from "../../../src-tauri/src/dure_backend_transport/operations.json";

export type DureBackendInvoke = (
	command: string,
	arguments_: Record<string, unknown>,
) => Promise<unknown>;

/** The operations a screen may send. The desktop reads the same file and
 * refuses any other name, so a new operation needs a line in it, with the
 * capability the backend declares for it. Those under `local` go to the
 * backend on this computer alone: a backend over SSH isn't checked for
 * their capabilities. */
export type DureBackendOperation =
	| keyof (typeof operations)["screens"]
	| keyof (typeof operations)["local"];

/** What a QA page may send as well. A release refuses these. */
export type DureBackendQaOperation =
	| DureBackendOperation
	| keyof (typeof operations)["qa"];

/** The app refused the operation itself and sent nothing. */
const OPERATION_NOT_LISTED = "backend_transport_operation_not_listed";

/** The app refused to send it from this window or on this route, and sent
 * nothing (`operation_capability.rs`). */
const REFUSED_HERE: ReadonlySet<string> = new Set([
	OPERATION_NOT_LISTED,
	"backend_transport_operation_local_only",
	"backend_transport_operation_full_window_only",
]);

export interface DureBackendIdentity {
	/** The live response, independent of the capabilities saved with a profile. */
	commandApproval?: boolean;
	id: string;
	generation: string;
}

export interface DureBackendResponse {
	backend: DureBackendIdentity;
	routeAuthority: DureBackendRouteAuthorityV1;
	result: Record<string, unknown>;
}

export type DureBackendRequestRouteV1 =
	| {
			readonly kind: "exact";
			readonly authority: DureBackendRouteAuthorityV1;
	  }
	| { readonly kind: "complete_selected_snapshot" };

interface DureBackendAuthorityObservation {
	readonly observationRevision: number;
}

/** One client-owned ordering fence for selected-route responses: which route
 * the client observes, moved only by the newest answer. Exact effects are
 * fenced directly by their route authority. */
export class DureBackendAuthorityFence {
	private observedRoute: DureBackendRouteAuthorityV1 | undefined;
	private observationRevision = 0;
	private acceptedObservationRevision = 0;

	begin(): DureBackendAuthorityObservation {
		return {
			observationRevision: ++this.observationRevision,
		};
	}

	currentRouteAuthority(): DureBackendRouteAuthorityV1 | undefined {
		return this.observedRoute;
	}

	accept(
		request: DureBackendAuthorityObservation,
		routeAuthority: DureBackendRouteAuthorityV1,
		observation: "strict_effect" | "complete_snapshot" = "strict_effect",
	): boolean {
		const sameRoute =
			this.observedRoute !== undefined &&
			sameDureBackendRouteAuthority(this.observedRoute, routeAuthority);
		// An answer that a later request overtook observes nothing. It stands
		// while it names the route already observed: requests that share a
		// fence, such as the reads of two conversations, are answered in any
		// order, and only one from another route is out of date (#3632).
		if (request.observationRevision < this.acceptedObservationRevision) {
			return sameRoute;
		}
		if (this.observedRoute && !sameRoute && observation === "strict_effect") {
			return false;
		}
		this.observedRoute = routeAuthority;
		this.acceptedObservationRevision = request.observationRevision;
		return true;
	}
}

export function parseDureBackendEnvelope(
	raw: unknown,
): DureBackendResponse | undefined {
	const envelope = record(raw);
	const result = record(envelope?.result);
	const routeAuthority = parseDureBackendRouteAuthority(
		envelope?.routeAuthority,
	);
	if (
		envelope?.schemaVersion !== 1 ||
		!token(envelope.backendId) ||
		!token(envelope.backendGeneration) ||
		!routeAuthority ||
		routeAuthority.backend.id !== envelope.backendId ||
		routeAuthority.backend.generation !== envelope.backendGeneration ||
		result?.schemaVersion !== 1
	) {
		return undefined;
	}
	return {
		backend: {
			id: envelope.backendId,
			...(typeof envelope.commandApproval === "boolean" && { commandApproval: envelope.commandApproval }),
			generation: envelope.backendGeneration,
		},
		routeAuthority,
		result,
	};
}

type DureOperationDispositionV1 =
	| "unassigned"
	| "stale_generation"
	| "retry_same"
	| "terminal";

export type DureRequestFailureV1 =
	| {
			kind: "operation";
			disposition: DureOperationDispositionV1;
	  }
	| { kind: "transport" }
	| { kind: "contract" }
	| { kind: "authority_changed" };

/** An error is stored, logged and sent in a crash report, so one whose route
 * stopped on the way names no jump host, neither in `message` nor in `details`:
 * `failedJumpHostOf` does, for Settings → Servers (#2458). */
export class DureBackendRequestError extends Error {
	readonly details?: Record<string, unknown>;
	readonly findings?: ReturnType<typeof privateFindings>;

	constructor(
		readonly code: string,
		message: string,
		readonly failure: DureRequestFailureV1,
		details?: Record<string, unknown>,
	) {
		const findings = code === "cloud_task_private" ? privateFindings(details?.findings) : undefined;
		super(
			findings ? code : failedJumpHostIn(details)
				? t("ipc.dureBackend.stoppedOnTheWay", { page: t("settings.nav.servers") })
				: message,
		);
		this.name = "DureBackendRequestError";
		this.findings = findings;
		this.details = findings ? { findings } : detailsWithoutJumpHost(this, details);
	}
}

/** The backend refused the request with `code`. */
export function dureBackendRefused(error: unknown, code: string): boolean {
	return error instanceof DureBackendRequestError && error.code === code;
}

/** The route the request was fenced to changed before it ran: read the
 * target again instead of retrying the same request. */
export function dureBackendAuthorityChanged(error: unknown): boolean {
	return (
		error instanceof DureBackendRequestError &&
		error.failure.kind === "authority_changed"
	);
}

const CAPABILITY_MISSING_CODES: readonly string[] = [
	"backend_transport_capability_missing",
	"backend_transport_profile_capability_missing",
];

/** The transport refused a request, before sending anything, because the
 * backend does not declare `capability`: it predates what was asked. */
export function dureBackendCapabilityMissing(
	error: unknown,
	capability: string,
): boolean {
	return (
		error instanceof DureBackendRequestError &&
		CAPABILITY_MISSING_CODES.includes(error.code) &&
		error.details?.capability === capability
	);
}

/** What the transport says when it got no answer from the backend: the
 * connection could not be opened or ended before an answer, the route of
 * the SSH config alias the profile follows could not be resolved, was
 * refused, stopped at a jump host or never reached the server (#2232), or
 * the profile's trust material to open it is missing. */
const UNREACHABLE_CODES: readonly string[] = [
	"backend_transport_unavailable",
	"backend_transport_eof",
	"backend_transport_ssh_failed",
	"backend_transport_ssh_route_unresolved",
	"backend_transport_ssh_route_refused",
	"backend_transport_ssh_route_failed",
	"backend_transport_ssh_route_unsupported",
	"backend_transport_jump_host_untrusted",
	"backend_transport_ssh_unavailable",
	"backend_transport_reference_unavailable",
];

/** One Work read deadline allows a six-second personal watch and the
 * first retry pause to finish before showing a wait. */
export const BACKEND_WAIT_MS = 10_000;
export type BackendWait = "waiting" | "busy" | "unreachable";

/** A deadline on an operation tells us nothing about the connection.
 * Only silence on the status check itself establishes that it is away. */
export function backendRequestWait(code: unknown, status = false) {
	if (code === "backend_request_deadline_exceeded" || code === "backend_transport_queue_timeout") return "waiting";
	if (code === "backend_transport_timeout") return status ? "unreachable" : "waiting";
	if (typeof code === "string" && UNREACHABLE_CODES.includes(code)) return "unreachable";
	return undefined;
}

/** The transport got no answer from the backend. An answer it could not
 * read, a refusal on this computer and a capability the profile lacks are
 * not: the backend may well be there. */
export function dureBackendUnreachable(error: unknown, status = false): boolean {
	return (
		error instanceof DureBackendRequestError &&
		backendRequestWait(error.code, status) === "unreachable"
	);
}

/** The backend refused for good: its answer is not the operation's, or the
 * operation refused it as terminal. A failure it may get past (no answer, a
 * busy queue, a restart, a backend still to be updated) is not. An error
 * that is not the transport's comes from this computer and won't pass
 * either. */
export function dureBackendRefusedForGood(error: unknown): boolean {
	if (!(error instanceof DureBackendRequestError)) return true;
	const { failure } = error;
	return (
		failure.kind === "contract" ||
		(failure.kind === "operation" && failure.disposition === "terminal")
	);
}

/** The transport got no answer, and the server's login shell said it found no
 * Dure gateway to run. A hint that no backend is there any more, not proof: a
 * dangling link or a missing library ends the same way. */
export function dureBackendGatewayNotFound(error: unknown): boolean {
	const failure = record(error);
	return (
		failure?.code === "backend_transport_ssh_failed" &&
		record(failure.details)?.gateway === "notFound"
	);
}

const NOT_PINNED_CODE = "backend_transport_host_key_not_pinned";

/** The profile pins no host key: Dure stopped trusting every key it pinned,
 * so nothing dials with it until it is pinned again (#2232). */
export function dureBackendNotPinned(error: unknown): boolean {
	return dureBackendRefused(error, NOT_PINNED_CODE);
}

const REPLACED_CODE = "backend_transport_generation_mismatch";

/** The backend the profile pins was replaced on its host by another
 * generation (#1932): the host's gateway said so, or the same backend
 * answered at another generation. Pinning the profile again reaches it. */
export function dureBackendReplaced(error: unknown): boolean {
	return dureBackendRefused(error, REPLACED_CODE);
}

/** Why a failed request never got to run on its backend. */
export type DureBackendReachFailure =
	| "unreachable"
	| "replaced"
	| "outdated"
	| "moved"
	| "shared";

/** The code a request to a Host's backend fails with when the profile pinned
 * for the Host still dials the address the Host had then. */
export const HOST_BACKEND_MOVED_CODE = "backend_host_moved";

/** The code a request to a Host's backend fails with when the backend at its
 * address isn't set up for it, and another registered Host has that address:
 * it is that Host's, or could be either's. */
export const HOST_BACKEND_SHARED_CODE = "backend_host_shared";

/** Reads `error`'s transport code, which a request made of several calls (a
 * Run) keeps on an error of its own. Undefined for every other failure: the
 * backend was reached. */
export function dureBackendReachFailure(
	error: unknown,
): DureBackendReachFailure | undefined {
	const code = record(error)?.code;
	if (typeof code !== "string") return undefined;
	// A profile that pins no host key reaches nothing either; Settings →
	// Backends says why.
	if (backendRequestWait(code, true) === "unreachable" || code === NOT_PINNED_CODE)
		return "unreachable";
	if (code === REPLACED_CODE) return "replaced";
	if (code === HOST_BACKEND_MOVED_CODE) return "moved";
	if (code === HOST_BACKEND_SHARED_CODE) return "shared";
	return CAPABILITY_MISSING_CODES.includes(code) ? "outdated" : undefined;
}

function token(value: unknown): value is string {
	if (typeof value !== "string" || value.length === 0 || value.length > 512) {
		return false;
	}
	return !Array.from(value).some((character) => {
		const code = character.charCodeAt(0);
		return code < 32 || code === 127;
	});
}

function operationDisposition(
	value: unknown,
): DureOperationDispositionV1 | undefined {
	return value === "unassigned" ||
		value === "stale_generation" ||
		value === "retry_same" ||
		value === "terminal"
		? value
		: undefined;
}

const PROJECT_ROOT_REFUSAL_KEYS: Readonly<Record<string, string>> = {
	backend_project_root_writable_by_others:
		"ipc.dureBackend.projectRootWritableByOthers",
	backend_project_root_unsafe: "ipc.dureBackend.projectRootUnsafe",
};

/** Localized advice when the backend refuses a project folder as unsafe
 * (mirroring `cli/lib/project-root-refusal.mjs`), or undefined for any other
 * code. `details.otherAccount`, which only a
 * backend on Windows sends, names an account that counts. */
export function projectRootRefusalMessage(code: string, details?: Record<string, unknown>): string | undefined {
	if (code === "backend_project_root_writable_by_others") {
		if (token(details?.otherAccount)) {
			return t("ipc.dureBackend.sharedProjectAccount", { account: details.otherAccount });
		}
		if (detectDesktopPlatform() === "windows") return t("ipc.dureBackend.sharedProjectAdvice");
	}
	const key = PROJECT_ROOT_REFUSAL_KEYS[code];
	return key ? t(key) : undefined;
}

export const answerSharedProject = (folder: string, identity: string, allow: boolean) =>
	invoke<void>("shared_project_answer", { folder, identity, allow });

export async function forgetSharedProject(folder: string) {
	if (detectDesktopPlatform() === "windows") await invoke("shared_project_forget", { folder });
}

export function dureBackendInvokeFailure(
	error: unknown,
	fallbackCode: string,
	fallbackMessage: string,
): DureBackendRequestError {
	if (error instanceof DureBackendRequestError) return error;
	const candidate = record(error);
	const details = record(candidate?.details);
	const disposition = operationDisposition(details?.disposition);
	const candidateCode = candidate?.code;
	const backendCode = token(candidateCode) ? candidateCode : undefined;
	const code = backendCode ?? fallbackCode;
	const rootRefusal = projectRootRefusalMessage(code, details);
	const message =
		code === OPERATION_NOT_LISTED
			? t("ipc.dureBackend.operationNotListed")
			: rootRefusal
				? rootRefusal
				: typeof candidate?.message === "string" && candidate.message
					? candidate.message
					: t(fallbackMessage);
	const failure: DureRequestFailureV1 = rootRefusal
		? { kind: "operation", disposition: "terminal" }
		: disposition
			? { kind: "operation", disposition }
			: REFUSED_HERE.has(code)
				? { kind: "operation", disposition: "terminal" }
				: backendCode === "backend_transport_authority_changed"
					? { kind: "authority_changed" }
					: backendCode && !backendCode.startsWith("backend_transport_")
						? { kind: "operation", disposition: "retry_same" }
						: { kind: "transport" };
	if (code === "antigravity_first_setup_open") {
		const key = details?.unchanged
			? "ipc.dureRun.antigravityUnchanged"
			: "ipc.dureRun.antigravityFirstSetup";
		const account = firstSetupLogin(details ?? {})
			?? t(details?.accountId ? "agents.account.unnamedLogin" : "work.new.defaultAccount");
		return new DureBackendRequestError(code, t(key, { account }), failure, details);
	}
	return new DureBackendRequestError(code, message, failure, details);
}

/** Whose message a request's turn input is, as the backend is told: only
 * the person's own, written at the app's composer, is marked. It names the
 * route the input came on, not an authenticated identity. The desktop sends
 * it only to a backend that reads it, and refuses no request for its lack. */
export type DureBackendInputOriginV1 = "person";

/** Sends what a screen may send. */
export type DureBackendRequester = (
	operation: DureBackendOperation,
	body: Record<string, unknown>,
	request?: DureBackendRequestRouteV1,
	inputOrigin?: DureBackendInputOriginV1,
) => Promise<DureBackendResponse>;

/** Shared generation-fenced IPC carrier. Domain clients still own parsing and
 * retry policy; this boundary validates the one backend envelope exactly once. */
export function createDureBackendRequester<
	Operation extends DureBackendQaOperation = DureBackendOperation,
>({
	profileId,
	invokeCommand = (command, arguments_) => invoke(command, arguments_),
	invalidResponseCode,
	invalidResponseMessage,
	backendChangedCode,
	backendChangedMessage,
	requestFailedCode,
	requestFailedMessage,
	authority,
}: {
	profileId?: string;
	invokeCommand?: DureBackendInvoke;
	invalidResponseCode: string;
	invalidResponseMessage: string;
	backendChangedCode: string;
	backendChangedMessage: string;
	requestFailedCode: string;
	requestFailedMessage: string;
	authority?: DureBackendAuthorityFence;
}) {
	const backendAuthority = authority ?? new DureBackendAuthorityFence();

	return async (
		operation: Operation,
		body: Record<string, unknown>,
		request?: DureBackendRequestRouteV1,
		inputOrigin?: DureBackendInputOriginV1,
	): Promise<DureBackendResponse> => {
		// An exact route is already the operation's sole authority. The selected
		// snapshot fence only orders unresolved selected-route observations; it
		// must not reinterpret or reject an explicit lease after the effect.
		const requestEpoch =
			request?.kind === "exact" ? undefined : backendAuthority.begin();
		let raw: unknown;
		try {
			notePageRead(operation);
			raw = await invokeCommand("dure_backend_request", {
				route: request
					? request.kind === "exact"
						? exactDureBackendRoute(request.authority)
						: selectedDureBackendRoute(profileId)
					: selectedDureBackendRoute(profileId),
				operation,
				body,
				...(inputOrigin ? { inputOrigin } : {}),
			});
		} catch (error) {
			throw dureBackendInvokeFailure(
				error,
				requestFailedCode,
				requestFailedMessage,
			);
		}
		const response = parseDureBackendEnvelope(raw);
		if (!response) {
			// Messages are re-resolved through t() at throw time: a requester
			// created at module scope receives its option strings before the app
			// language is set, and t() on already-translated text is a no-op.
			throw new DureBackendRequestError(
				invalidResponseCode,
				t(invalidResponseMessage),
				{ kind: "contract" },
			);
		}
		const { backend, routeAuthority, result } = response;
		// A request waits for the app's backend start, as a send does, so its
		// answer proves sends can reach the backend again.
		dureBackendAnswers.note(routeAuthority.profileId);
		if (
			request?.kind === "exact" &&
			!sameDureBackendRouteAuthority(request.authority, routeAuthority)
		) {
			throw new DureBackendRequestError(
				backendChangedCode,
				t(backendChangedMessage),
				{ kind: "authority_changed" },
			);
		}
		if (
			requestEpoch &&
			!backendAuthority.accept(
				requestEpoch,
				routeAuthority,
				request?.kind === "complete_selected_snapshot"
					? "complete_snapshot"
					: "strict_effect",
			)
		) {
			throw new DureBackendRequestError(
				backendChangedCode,
				t(backendChangedMessage),
				{ kind: "authority_changed" },
			);
		}
		return { backend, routeAuthority, result };
	};
}

/** Resolves the currently selected profile to one exact route without opening
 * a backend request connection. Callers retain the returned authority across
 * every effect in one logical operation. */
export async function resolveSelectedDureBackendRouteAuthority(
	profileId: string | undefined,
	invokeCommand: DureBackendInvoke = (command, arguments_) =>
		invoke(command, arguments_),
): Promise<DureBackendRouteAuthorityV1> {
	let raw: unknown;
	try {
		raw = await invokeCommand("dure_backend_route_assert", {
			route: selectedDureBackendRoute(profileId),
		});
	} catch (error) {
		throw dureBackendInvokeFailure(
			error,
			"backend_transport_authority_changed",
			"ipc.dureBackend.generationChanged",
		);
	}
	const observed = parseDureBackendRouteAuthority(raw);
	if (
		!observed ||
		(profileId !== undefined && observed.profileId !== profileId)
	) {
		throw new DureBackendRequestError(
			"backend_transport_authority_changed",
			t("ipc.dureBackend.generationChanged"),
			{ kind: "authority_changed" },
		);
	}
	return observed;
}

/** Rechecks an already observed route without opening a backend connection.
 * Remote callers use this immediately before SSH preflight and then pass the
 * same authority to credential registration and runtime mutation. */
export async function assertDureBackendRouteAuthority(
	authority: DureBackendRouteAuthorityV1,
	invokeCommand: DureBackendInvoke = (command, arguments_) =>
		invoke(command, arguments_),
): Promise<DureBackendRouteAuthorityV1> {
	let raw: unknown;
	try {
		raw = await invokeCommand("dure_backend_route_assert", {
			route: exactDureBackendRoute(authority),
		});
	} catch (error) {
		throw dureBackendInvokeFailure(
			error,
			"backend_transport_authority_changed",
			"ipc.dureBackend.generationChanged",
		);
	}
	const observed = parseDureBackendRouteAuthority(raw);
	if (!observed || !sameDureBackendRouteAuthority(observed, authority)) {
		throw new DureBackendRequestError(
			"backend_transport_authority_changed",
			t("ipc.dureBackend.generationChanged"),
			{ kind: "authority_changed" },
		);
	}
	return observed;
}

/** Connect the selected backend before native Browser QA starts observing it. */
export const probeSelectedDureBackend = () =>
	invoke("dure_backend_request", {
		route: selectedDureBackendRoute(),
		operation: "projects.list" satisfies DureBackendOperation,
		body: { schemaVersion: 1, maxItems: 1 },
	});
