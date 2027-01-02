import type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/agents/agentRuntimeLaunchSelectionTypes";
import { keptLoginCause, keptLoginMessage } from "@/lib/agents/ownLoginCause";
import { isSourceBusyRefusal } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import { CONVERSATION_WRITER_REASONS } from "../../../cli/lib/contracts/conversation-writer-reasons.mjs";
import {
	type AgentProjectMovePlan,
	isAgentProjectMovePlan,
} from "../../../cli/lib/contracts/agent-project-move.mjs";

export type { DureAgentRuntimeLaunchSelectionV1 } from "@/lib/agents/agentRuntimeLaunchSelectionTypes";

import type {
	AgentRuntimeInteractionProfileV1,
	DureAgentRuntimeAtRestAnswerV1,
	DureAgentRuntimeIntentSelectionV1,
	DureAgentRuntimeProjectionContextV1,
	DureAgentRuntimeProjectionInspectResultV1,
	DureAgentRuntimeRepairCandidateV1,
	DureAgentRuntimeSourceSnapshotV1,
	DureAgentRuntimeTargetFailureKindV1,
	DureAgentRuntimeTransitionResultV1,
	DureProviderPermissionModeV1,
} from "./dureAgentRuntimeTypes";

export type {
	AgentRuntimeAtRestV1,
	AgentRuntimeInteractionProfileV1,
	AgentRuntimeTransitionProjectionV1,
	DureAgentRuntimeInspectResultV1,
	DureAgentRuntimeLaunchSelectionTargetV1,
	DureAgentRuntimeProjectionContextV1,
	DureAgentRuntimeProjectionInspectResultV1,
	DureAgentRuntimeRepairIntentV1,
	DureAgentRuntimeSourceStopPolicyV1,
	DureAgentRuntimeTransitionIntentV1,
	DureAgentRuntimeTransitionResultV1,
	DureProviderPermissionModeV1,
	NativeRuntimeTransitionProjectionV1,
	StructuredRuntimeTransitionProjectionV1,
} from "./dureAgentRuntimeTypes";

import {
	type AgentExecutionProfileV1,
	isAgentCredentialReferenceV1,
	parseAgentExecutionProfileV1,
	parseAgentInteractionBindingV1,
	sameAgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import { parseTurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import type { HmuxManagedGenerationV1 } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { parseHmuxManagedGenerationV1 } from "@/lib/hmux/identity/hmuxManagedGeneration";
import { t } from "@/lib/i18n";
import {
	createRuntimeObservationClient,
	type DureAgentRuntimeObservationClient,
} from "@/lib/ipc/dureAgentRuntimeObservationClient";
import {
	createDureBackendRequester,
	DureBackendAuthorityFence,
	type DureBackendIdentity,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendInvokeFailure,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { type DureAgentStopCallerV1, withAgentStopCaller } from "@/lib/ipc/dureAgentStop";
import type { ProjectAccountsManualMoveOverrideV1 } from "@/lib/ipc/dureProjectAccounts";
import {
	isDureBackendProfileIdV1,
	isDureDomainIdV1,
	isDureProviderConversationRefV1,
} from "@/lib/ipc/dureProtocolIdentity";
import {
	nonEmptyString,
	nonNegativeInteger,
	positiveInteger,
	asRecord as record,
} from "@/lib/payloadGuards";
import type { Provider } from "@/types";
import {
	agentRuntimeHeldWake,
	agentRuntimeRestingSinceMs,
	agentRuntimeTransitionBody,
	agentRuntimeWakeTarget,
	parseAgentRuntimeAtRest,
	parseAgentRuntimeInspectionEnvelope,
	parseAgentRuntimeTransitionEnvelope,
	parseAgentRuntimeWaitingEnvelope,
	type RuntimeProjectionContextV1,
	type RuntimeReceiptEnvelope,
	type RuntimeTransitionIntent,
	hasRequiredRuntimeFields as requiredFields,
} from "../../../cli/lib/contracts/agent-runtime.mjs";
import { isConversationAgent } from "../../../cli/lib/contracts/conversation-writer-reasons.mjs";
import {
	isProviderEffortSelection,
	isProviderModelSelection,
} from "../../../cli/lib/contracts/provider-launch-selection.mjs";

const PROVIDER_DIAGNOSTIC_CODE = /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,159}$/;

/** The selected source still owns active work or retained input. Destructive
 * replacement requires a fresh transition with explicit discard authority. */
export class DureAgentRuntimeSourceActiveError extends Error {
	readonly condition = "source_active" as const;

	constructor(
		readonly requestError: DureBackendRequestError,
		readonly expectedSourceRevision?: number,
	) {
		super(sourceActiveMessage(requestError));
		this.name = "DureAgentRuntimeSourceActiveError";
	}

	/** Why the stop kept the session, when it was the session's own login
	 * (#2662). Neither waiting nor a stop that discards helps: that stop
	 * needs the same login. */
	get loginFailure(): string | undefined {
		return keptLoginCause(
			this.requestError.code,
			this.requestError.details?.reasonCode,
			this.requestError.details?.reasonLogin,
		);
	}

	/** The stop kept the session for a reason found on the login a switch
	 * goes to, which the backend names as `reasonLogin`: the codes are the
	 * same as for the session's own login. Older backends never name it
	 * (#2662). */
	get keptForTargetLogin(): boolean {
		const { code, details } = this.requestError;
		return (
			code === "agent_runtime_source_retained" &&
			details?.reasonLogin === "target"
		);
	}

	/** The stop kept the session because another session claimed its
	 * conversation and no release was seen, and only one session may write a
	 * conversation (#2880). Neither waiting nor a stop that discards helps:
	 * the change can go once that session has ended. */
	get writerHeld(): boolean {
		return keptForWriter(this.requestError);
	}

	/** A later idle moment can admit the same change: the session was busy,
	 * refused before admission or kept by a stop that found it busy, or the
	 * stop kept it without a `reasonCode`, as when it changed between the
	 * look and the stop (#2662, #2877); a `keptCause` beside it is for
	 * reports only (#4040). A session kept for a reason it names can't be
	 * waited out. */
	get waitable(): boolean {
		const { code, details } = this.requestError;
		return (
			isSourceBusyRefusal(code, details?.reasonCode) ||
			(code === "agent_runtime_source_retained" &&
				typeof details?.reasonCode !== "string")
		);
	}
}

/** The backend refused a change, and a read of the runtime after it found
 * the revision the change was asked from: nothing stopped or changed, and the
 * same change can be asked again (#2662, #2877). The code, message and
 * details are the backend's; `submitted` says, across a window bridge too,
 * that nothing it asked for still runs. */
export class DureAgentRuntimeChangeRefusal extends DureBackendRequestError {
	readonly submitted = false;
	constructor(refusal: DureBackendRequestError) {
		super(refusal.code, refusal.message, refusal.failure, refusal.details);
		this.name = "DureAgentRuntimeChangeRefusal";
	}
}

/** What the read after a change's error found of it (#2662): still driven by
 * the backend, so not asked again, or not learnt in time. */
export type DureAgentRuntimeChangeProgress = "under_way" | "unconfirmed";

export class DureAgentRuntimeChangeInProgress extends DureBackendRequestError {
	constructor(
		failure: DureBackendRequestError,
		readonly outcome: DureAgentRuntimeChangeProgress,
		/** As read: only at `admitted` does another change replace it. */
		readonly stage?: string,
	) {
		super(failure.code, failure.message, failure.failure, failure.details);
		this.name = "DureAgentRuntimeChangeInProgress";
	}
}

const keptForWriter = ({ code, details }: DureBackendRequestError) =>
	code === "agent_runtime_source_retained" &&
	typeof details?.reasonCode === "string" &&
	CONVERSATION_WRITER_REASONS.includes(details.reasonCode);

/** A kept source names its own failed login (#2662), or another session's
 * claim on its conversation (#2880): the causes a person can see and act on
 * there. Any other kept source can't say more. */
function sourceActiveMessage(requestError: DureBackendRequestError): string {
	const login = keptLoginMessage(
		requestError.code,
		requestError.details?.reasonCode,
		requestError.details?.reasonLogin,
	);
	if (login) return login;
	if (keptForWriter(requestError)) return t("agents.runtime.sourceKeptWriter");
	return t(
		requestError.code === "agent_runtime_source_retained"
			? "agents.runtime.sourceRetained"
			: "agents.runtime.sourceActive",
	);
}

const PROVIDER_PERMISSION_MODES: readonly string[] = [
	"default",
	"auto_edit",
	"plan",
	"skip_permissions",
] satisfies readonly DureProviderPermissionModeV1[];

export function isProviderPermissionMode(
	value: unknown,
): value is DureProviderPermissionModeV1 {
	return typeof value === "string" && PROVIDER_PERMISSION_MODES.includes(value);
}

/** Backend text is shown only when it is short and free of control characters. */
function displayableDetail(value: unknown): string | undefined {
	return typeof value === "string" &&
		value.length <= 512 &&
		!/\p{Cc}/u.test(value)
		? value
		: undefined;
}

/** The backend's own account of a refused transition, bounded for display:
 * its refusal code when identifier-shaped, and its typed reason code or,
 * failing that, the error's message. A rejection that did not come from the
 * backend carries neither, so callers keep their generic copy. */
export interface DureAgentRuntimeTransitionFailureV1 {
	readonly code?: string;
	readonly reason?: string;
	/** The whole failure in words, when the answer says why and what helps:
	 * a session kept on its own failed login (#2662), or for another session's
	 * claim on its conversation (#2880). Shown instead of the code, the reason
	 * and the advice to retry, which can't help there. */
	readonly sentence?: string;
}

export function agentRuntimeTransitionFailure(
	error: unknown,
): DureAgentRuntimeTransitionFailureV1 {
	if (
		error instanceof DureAgentRuntimeSourceActiveError &&
		(error.loginFailure || error.writerHeld)
	) {
		return { sentence: error.message };
	}
	const refusal =
		error instanceof DureAgentRuntimeSourceActiveError
			? error.requestError
			: error;
	if (!(refusal instanceof DureBackendRequestError)) return {};
	const code = PROVIDER_DIAGNOSTIC_CODE.test(refusal.code)
		? refusal.code
		: undefined;
	const reason =
		displayableDetail(refusal.details?.reasonCode) ||
		displayableDetail(
			error instanceof DureAgentRuntimeSourceActiveError
				? error.message
				: refusal.message,
		) ||
		undefined;
	return {
		...(code === undefined ? {} : { code }),
		...(reason === undefined ? {} : { reason }),
	};
}

/** A refused runtime transition in the plain form a window bridge carries, so
 * the requesting window decides from it exactly as the source pane would. */
export interface DureAgentRuntimeTransitionRefusalV1 {
	readonly code: string;
	readonly message: string;
	readonly details?: Record<string, unknown>;
	/** The source is still active; replacing it needs this exact revision. */
	readonly sourceActive?: { readonly expectedSourceRevision?: number };
}

/** The transferable form of a backend transition refusal; undefined for an
 * error that did not come from the backend. */
export function agentRuntimeTransitionRefusal(
	error: unknown,
): DureAgentRuntimeTransitionRefusalV1 | undefined {
	const sourceActive =
		error instanceof DureAgentRuntimeSourceActiveError ? error : undefined;
	const request = sourceActive ? sourceActive.requestError : error;
	if (!(request instanceof DureBackendRequestError)) return undefined;
	const disposition =
		request.failure.kind === "operation"
			? { disposition: request.failure.disposition }
			: {};
	return {
		code: request.code,
		message: request.message,
		details: { ...request.details, ...disposition },
		...(sourceActive
			? {
					sourceActive:
						sourceActive.expectedSourceRevision === undefined
							? {}
							: { expectedSourceRevision: sourceActive.expectedSourceRevision },
				}
			: {}),
	};
}

export function parseAgentRuntimeTransitionRefusal(
	value: unknown,
): DureAgentRuntimeTransitionRefusalV1 | undefined {
	const candidate = record(value);
	if (
		!candidate ||
		!nonEmptyString(candidate.code) ||
		candidate.code.length > 512 ||
		typeof candidate.message !== "string" ||
		candidate.message.length > 4_096
	)
		return undefined;
	const details =
		candidate.details === undefined ? undefined : record(candidate.details);
	if (candidate.details !== undefined && !details) return undefined;
	let sourceActive: DureAgentRuntimeTransitionRefusalV1["sourceActive"];
	if (candidate.sourceActive !== undefined) {
		const active = record(candidate.sourceActive);
		if (
			!active ||
			(active.expectedSourceRevision !== undefined &&
				!nonNegativeInteger(active.expectedSourceRevision))
		)
			return undefined;
		sourceActive =
			active.expectedSourceRevision === undefined
				? {}
				: { expectedSourceRevision: active.expectedSourceRevision as number };
	}
	return {
		code: candidate.code,
		message: candidate.message,
		...(details ? { details } : {}),
		...(sourceActive ? { sourceActive } : {}),
	};
}

/** The error the source pane's own surface would have seen for a refusal. */
export function agentRuntimeTransitionRefusalError(
	refusal: DureAgentRuntimeTransitionRefusalV1,
): Error {
	const request = dureBackendInvokeFailure(
		refusal,
		refusal.code,
		refusal.message,
	);
	return refusal.sourceActive
		? new DureAgentRuntimeSourceActiveError(
				request,
				refusal.sourceActive.expectedSourceRevision,
			)
		: request;
}

function normalizeTransitionError(error: unknown): unknown {
	if (!(error instanceof DureBackendRequestError)) return error;
	if (
		error.code === "agent_runtime_source_busy" ||
		error.code === "agent_runtime_source_retained"
	) {
		return new DureAgentRuntimeSourceActiveError(error);
	}
	if (error.code === "agent_runtime_structured_profile_unavailable") {
		return new DureBackendRequestError(
			error.code,
			displayableDetail(error.details?.detail) ??
				t("agents.runtime.chatUnavailable"),
			error.failure,
			error.details,
		);
	}
	return error;
}

interface DureAgentRuntimeTransitionRequestV1
	extends RuntimeTransitionIntent<AgentExecutionProfileV1> {
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly projectAccountsOverride?: ProjectAccountsManualMoveOverrideV1;
}

export interface DureAgentRuntimeClient
	extends DureAgentRuntimeObservationClient {
	inspectTransitionIntent<Candidate extends DureAgentRuntimeRepairCandidateV1>(
		required: Candidate,
	): Promise<Candidate & DureAgentRuntimeIntentSelectionV1>;
	transition(
		request: DureAgentRuntimeTransitionRequestV1,
	): Promise<DureAgentRuntimeTransitionResultV1>;
	/** The same change, kept by the backend until the agent rests where it
	 * would have been refused as busy (#3902). Only for a backend that
	 * declares `agent_runtime.transition.at_rest.v1`. */
	transitionAtRest(
		request: DureAgentRuntimeTransitionRequestV1 & {
			/** `goesOn` only for one that declares
			 * `agent_runtime.transition.at_rest.goes_on.v1`. */
			readonly atRest: { readonly replaces?: string; readonly goesOn?: true };
		},
	): Promise<DureAgentRuntimeAtRestAnswerV1>;
	reconcileNativeRehost(
		request: DureAgentRuntimeNativeRehostRequestV1 | {
			readonly agentId: string;
			readonly operationId: string;
			readonly sourceSessionId: string;
			readonly sourceWorkspaceId: string;
			readonly routeAuthority: DureBackendRouteAuthorityV1;
		},
	): Promise<DureAgentRuntimeTransitionResultV1>;
	publishNativeResume(
		request: DureAgentRuntimeNativeResumeRequestV1,
	): Promise<DureAgentRuntimeTransitionResultV1>;
	stop(
		agentId: string,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<void>;
	remove(
		agentId: string,
		routeAuthority: DureBackendRouteAuthorityV1,
		stopCaller?: DureAgentStopCallerV1,
	): Promise<void>;
}

interface DureAgentRuntimeNativeRehostRequestV1 {
	readonly agentId: string;
	readonly operationId: string;
	readonly providerId: Provider;
	readonly targetCredential:
		| { readonly kind: "provider_default" }
		| {
				readonly kind: "credential_reference";
				readonly referenceId: string;
		  };
	readonly source: HmuxManagedGenerationV1 & {
		readonly sessionId: string;
		readonly workspaceId: string;
	};
	readonly target: HmuxManagedGenerationV1 & {
		readonly sessionId: string;
		readonly workspaceId: string;
	};
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

interface DureAgentRuntimeNativeResumeRequestV1 {
	readonly agentId: string;
	readonly operationId: string;
	readonly providerId: Provider;
	readonly targetCredential:
		| { readonly kind: "provider_default" }
		| {
				readonly kind: "credential_reference";
				readonly referenceId: string;
		  };
	readonly providerConversationRef: string;
	readonly permissionMode: DureProviderPermissionModeV1;
	readonly launchIdempotencyKey: string;
	readonly target: HmuxManagedGenerationV1 & {
		readonly sessionId: string;
		readonly workspaceId: string;
	};
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

function parseInspectedLaunchSelection(
	value: unknown,
): DureAgentRuntimeLaunchSelectionV1 | undefined {
	const selection = record(value);
	if (
		!selection ||
		!requiredFields(
			selection,
			["permissionMode"],
			...(selection.model === undefined ? [] : (["model"] as const)),
			...(selection.effort === undefined ? [] : (["effort"] as const)),
		) ||
		(selection.model !== undefined &&
			!isProviderModelSelection(selection.model)) ||
		(selection.effort !== undefined &&
			!isProviderEffortSelection(selection.effort)) ||
		!isProviderPermissionMode(selection.permissionMode)
	) {
		return undefined;
	}
	return {
		model: typeof selection.model === "string" ? selection.model : null,
		effort: typeof selection.effort === "string" ? selection.effort : null,
		permissionMode: selection.permissionMode,
	};
}

function parseRuntimeSourceSnapshot(
	value: unknown,
): DureAgentRuntimeSourceSnapshotV1 | undefined {
	const source = record(value);
	const launchSelection = parseInspectedLaunchSelection(
		source?.launchSelection,
	);
	const executionProfile =
		source?.executionProfile === undefined
			? undefined
			: parseAgentExecutionProfileV1(source.executionProfile);
	if (
		!source ||
		!requiredFields(source, [
			"selectionRevision",
			"interactionProfile",
			"launchSelection",
		]) ||
		!positiveInteger(source.selectionRevision) ||
		(source.interactionProfile !== "native_cli" &&
			source.interactionProfile !== "structured_protocol") ||
		!launchSelection ||
		(source.executionProfile !== undefined && !executionProfile)
	) {
		return undefined;
	}
	return {
		selectionRevision: source.selectionRevision,
		interactionProfile: source.interactionProfile,
		launchSelection,
		...(executionProfile ? { executionProfile } : {}),
	};
}

function provider(value: unknown): value is Provider {
	return PROVIDER_IDS.some((candidate) => candidate === value);
}

function targetFailureKind(
	value: unknown,
): value is DureAgentRuntimeTargetFailureKindV1 {
	return (
		value === "target_invalid" ||
		value === "runtime_unavailable" ||
		value === "credential_unavailable" ||
		value === "credential_stale" ||
		value === "launch_failed" ||
		value === "identity_mismatch" ||
		value === "authority_publish_failed"
	);
}

function contractError() {
	return new DureBackendRequestError(
		"agent_runtime_transition_response_invalid",
		t("agents.runtime.switchFailed"),
		{ kind: "contract" },
	);
}

function parseProjectionContext(
	context: RuntimeProjectionContextV1,
): DureAgentRuntimeProjectionContextV1 {
	if (!provider(context.agent.providerId)) throw contractError();
	const movement = context.workspaceMove;
	// The provider it ran on when it changed projects: another than the
	// agent's own once it went on with that one (#2857).
	const structured = movement?.sourceStructuredBinding;
	const movedOn = structured?.providerId;
	if (movedOn !== undefined && !provider(movedOn)) throw contractError();
	return {
		...context,
		workspaceMove: movement
			? {
					...movement,
					sourceStructuredBinding:
						structured && movedOn
							? { ...structured, providerId: movedOn }
							: undefined,
				}
			: undefined,
		agent: {
			...context.agent,
			providerId: context.agent.providerId as Provider,
		},
	};
}

function parseTransitionResult(
	raw: Record<string, unknown>,
	expectedAgentId: string,
	expectedInteractionProfile: AgentRuntimeInteractionProfileV1 | undefined,
	backend: DureBackendIdentity,
	routeAuthority: DureBackendRouteAuthorityV1,
	requireConversation = true,
): DureAgentRuntimeTransitionResultV1 {
	const result = parseAgentRuntimeTransitionEnvelope(raw, expectedAgentId);
	if (!result) throw contractError();
	return parseRuntimeReceipt(
		result.receipt,
		expectedAgentId,
		expectedInteractionProfile,
		backend,
		routeAuthority,
		requireConversation,
	);
}

function parseRuntimeReceipt(
	receipt: RuntimeReceiptEnvelope,
	expectedAgentId: string,
	expectedInteractionProfile: AgentRuntimeInteractionProfileV1 | undefined,
	backend: DureBackendIdentity,
	routeAuthority: DureBackendRouteAuthorityV1,
	requireConversation: boolean,
): DureAgentRuntimeTransitionResultV1 {
	const executionProfile = parseAgentExecutionProfileV1(
		receipt.executionProfile,
	);
	if (
		!requiredFields(
			receipt,
			[
				"schemaVersion",
				"agentId",
				"selectionRevision",
				"providerId",
				"executionProfile",
				"permissionMode",
				"providerConversationRef",
				"authority",
				"launchIdempotencyKey",
			],
			// The backend omits absent launch selections entirely.
			...(receipt.model === undefined ? [] : (["model"] as const)),
			...(receipt.effort === undefined ? [] : (["effort"] as const)),
		) ||
		(receipt.model !== undefined && !isProviderModelSelection(receipt.model)) ||
		(receipt.effort !== undefined &&
			!isProviderEffortSelection(receipt.effort)) ||
		!isProviderPermissionMode(receipt.permissionMode) ||
		!provider(receipt.providerId) ||
		!executionProfile ||
		!(
			receipt.providerConversationRef === null ||
			nonEmptyString(receipt.providerConversationRef)
		) ||
		(requireConversation && receipt.providerConversationRef === null)
	) {
		throw contractError();
	}
	// A reason this client does not know continues nothing it can say.
	const reason = receipt.continuesTurnStoppedBy;
	const continuesTurnStoppedBy = parseTurnFailureReason(typeof reason === "string" ? reason : undefined);
	const common = {
		backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
		agentId: expectedAgentId,
		selectionRevision: receipt.selectionRevision,
		...(receipt.transitionLineage
			? { transitionLineage: receipt.transitionLineage }
			: {}),
		...(continuesTurnStoppedBy ? { continuesTurnStoppedBy } : {}),
		providerId: receipt.providerId,
		executionProfile,
		providerConversationRef: receipt.providerConversationRef,
		launchSelection: {
			model: typeof receipt.model === "string" ? receipt.model : null,
			effort: typeof receipt.effort === "string" ? receipt.effort : null,
			permissionMode: receipt.permissionMode,
		},
	} as const;
	const authority = record(receipt.authority);
	const interactionProfile = authority?.interactionProfile;
	// Native authority is already fenced by the exact Host generation. Its
	// credential reference may remain generation-unclaimed when Resume launched
	// successfully without a credential-registry dependency; structured
	// authority still requires an exact backend-owned generation.
	if (
		(interactionProfile !== "structured_protocol" &&
			interactionProfile !== "native_cli") ||
		(expectedInteractionProfile !== undefined &&
			expectedInteractionProfile !== interactionProfile) ||
		(executionProfile.kind === "credential_reference" &&
			executionProfile.credential_generation === null &&
			(interactionProfile !== "native_cli" ||
				(receipt.selectionRevision > 1 &&
					receipt.launchIdempotencyKey === null)))
	) {
		throw contractError();
	}
	if (interactionProfile === "structured_protocol") {
		const binding = parseAgentInteractionBindingV1(authority?.binding);
		if (
			!authority ||
			!requiredFields(authority, ["interactionProfile", "binding"]) ||
			authority.interactionProfile !== "structured_protocol" ||
			receipt.launchIdempotencyKey !== null ||
			!binding ||
			binding.agentId !== expectedAgentId ||
			binding.providerId !== receipt.providerId ||
			binding.providerConversationRef !== receipt.providerConversationRef ||
			!sameAgentExecutionProfileV1(binding.executionProfile, executionProfile)
		) {
			throw contractError();
		}
		return {
			...common,
			interactionProfile: "structured_protocol",
			interactionSessionId: binding.interactionSessionId,
			binding,
		};
	}
	const checkpoint = record(authority?.authority);
	const binding = record(checkpoint?.binding);
	const stopFence = parseHmuxManagedGenerationV1(
		checkpoint && {
			runnerPrincipal: checkpoint.runnerPrincipal,
			runnerInstance: checkpoint.runnerInstance,
			channelEpoch: checkpoint.channelEpoch,
			hostInstanceId: checkpoint.hostInstanceId,
			terminalEpoch: checkpoint.terminalEpoch,
		},
	);
	const expectedCredentialId =
		executionProfile.kind === "credential_reference"
			? executionProfile.reference_id
			: null;
	if (
		!authority ||
		!requiredFields(authority, ["interactionProfile", "authority"]) ||
		authority.interactionProfile !== "native_cli" ||
		!checkpoint ||
		!requiredFields(checkpoint, [
			"schemaVersion",
			"binding",
			"runtimeWorkspaceId",
			"runnerPrincipal",
			"runnerInstance",
			"channelEpoch",
			"hostInstanceId",
			"terminalEpoch",
			"updatedAtMs",
		]) ||
		checkpoint.schemaVersion !== 1 ||
		!binding ||
		!requiredFields(binding, [
			"agentId",
			"runtimeKindId",
			"sessionId",
			"providerConversationId",
			"credentialReferenceId",
			"bindingGeneration",
			"boundAtMs",
		]) ||
		binding.agentId !== expectedAgentId ||
		binding.runtimeKindId !== "runtime.hmux" ||
		!isDureDomainIdV1(binding.sessionId) ||
		binding.providerConversationId !== receipt.providerConversationRef ||
		binding.credentialReferenceId !== expectedCredentialId ||
		!positiveInteger(binding.bindingGeneration) ||
		!nonNegativeInteger(binding.boundAtMs) ||
		!isDureDomainIdV1(checkpoint.runtimeWorkspaceId) ||
		!nonNegativeInteger(checkpoint.updatedAtMs) ||
		!stopFence ||
		!(
			receipt.launchIdempotencyKey === null ||
			isDureDomainIdV1(receipt.launchIdempotencyKey)
		) ||
		(requireConversation && receipt.launchIdempotencyKey === null)
	) {
		throw contractError();
	}
	const { resumeFromPreference } = receipt;
	const schedule = record(receipt.scheduleNotice);
	const notice = schedule ?? record(receipt.turnNotice);
	return {
		...common,
		...(resumeFromPreference === "summary" || resumeFromPreference === "full" ? { resumeFromPreference } : {}),
		...((notice?.state === "failed" || notice?.state === "uncertain") && positiveInteger(notice.revision)
			? { scheduleNotice: {
				state: notice.state, revision: notice.revision,
				...(!schedule && { turn: true as const }), ...(schedule?.handover === true && { handover: true as const }),
			} }
			: provider(receipt.movedFromProvider)
				? { scheduleNotice: {
						state: "moved" as const, revision: 0 as const, from: receipt.movedFromProvider, to: receipt.providerId, executionProfile,
						...(continuesTurnStoppedBy && { stoppedBy: continuesTurnStoppedBy }),
					} }
				: {}),
		interactionProfile: "native_cli",
		sessionId: binding.sessionId,
		workspaceId: checkpoint.runtimeWorkspaceId,
		launchIdempotencyKey: receipt.launchIdempotencyKey,
		stopFence,
	};
}

function parseInspectResult(
	raw: Record<string, unknown>,
	expectedAgentId: string,
	backend: DureBackendIdentity,
	routeAuthority: DureBackendRouteAuthorityV1,
): DureAgentRuntimeProjectionInspectResultV1 {
	const result = parseAgentRuntimeInspectionEnvelope(raw, expectedAgentId);
	if (!result) throw contractError();
	const common = {
		backend,
		backendProfileId: routeAuthority.profileId,
		routeAuthority,
	} as const;
	if (result.state === "stable") {
		const receipt = parseRuntimeReceipt(
			result.receipt,
			expectedAgentId,
			undefined,
			backend,
			routeAuthority,
			false,
		);
		return {
			state: "stable",
			...receipt,
			...(result.pendingNativeRehost && { pendingNativeRehost: result.pendingNativeRehost }),
			projectionContext: parseProjectionContext(result.projectionContext),
			...atRestOf(result),
		};
	}
	if (result.state === "unmanaged") {
		return { state: "unmanaged", agentId: expectedAgentId, ...common };
	}
	if (result.state === "closed") {
		const closedBy: "runtime_stop" | "agent_removal" | undefined =
			result.closedBy === "runtime_stop" || result.closedBy === "agent_removal"
				? result.closedBy
				: undefined;
		const providerConversationRef = isDureProviderConversationRefV1(
			result.providerConversationRef,
		)
			? result.providerConversationRef
			: undefined;
		if (
			!isDureDomainIdV1(result.operationId) ||
			(result.stage !== "admitted" && result.stage !== "stopped") ||
			(result.closedBy !== undefined && closedBy === undefined) ||
			(result.providerConversationRef !== undefined &&
				result.providerConversationRef !== null &&
				providerConversationRef === undefined)
		) {
			throw contractError();
		}
		const closed = {
			state: "closed",
			agentId: expectedAgentId,
			operationId: result.operationId,
			stage: result.stage,
			...(closedBy !== undefined ? { closedBy } : {}),
			...(result.stage === "stopped" && closedBy === "runtime_stop" &&
				isConversationAgent(result.continuedIn) &&
				result.continuedIn.agentId !== expectedAgentId &&
				{ continuedIn: result.continuedIn }),
			...(providerConversationRef !== undefined
				? { providerConversationRef }
				: {}),
			...common,
		} as const;
		if (result.projectionContext === undefined) return closed;
		const source = parseRuntimeSourceSnapshot(result.source);
		if (!source) throw contractError();
		const current = {
			...closed,
			source,
		};
		return {
			...current,
			projectionContext: parseProjectionContext(result.projectionContext),
		};
	}
	const executionProfile = parseAgentExecutionProfileV1(
		result.targetExecutionProfile,
	);
	const failure = record(result.targetFailure);
	if (
		!isDureDomainIdV1(result.operationId) ||
		!positiveInteger(result.journalRevision) ||
		(result.stage !== "admitted" &&
			result.stage !== "source_stopped" &&
			result.stage !== "repair_required" &&
			result.stage !== "target_started") ||
		(result.targetInteractionProfile !== "native_cli" &&
			result.targetInteractionProfile !== "structured_protocol") ||
		!executionProfile ||
		(executionProfile.kind === "credential_reference" &&
			executionProfile.credential_generation === null) ||
		(result.stage === "repair_required"
			? !failure ||
				!requiredFields(failure, ["kind", "providerCode"]) ||
				!targetFailureKind(failure.kind) ||
				!nonEmptyString(failure.providerCode) ||
				!PROVIDER_DIAGNOSTIC_CODE.test(failure.providerCode)
			: failure !== undefined)
	) {
		throw contractError();
	}
	if (result.stage === "repair_required") {
		const required = {
			state: "repair_required",
			agentId: expectedAgentId,
			operationId: result.operationId,
			journalRevision: result.journalRevision,
			targetInteractionProfile: result.targetInteractionProfile,
			targetExecutionProfile: executionProfile,
			failureKind: failure!.kind as DureAgentRuntimeTargetFailureKindV1,
			providerCode: failure!.providerCode as string,
			...(typeof failure!.check === "string" &&
			PROVIDER_DIAGNOSTIC_CODE.test(failure!.check)
				? { failureCheck: failure!.check }
				: {}),
			...common,
		} as const;
		return {
			...required,
			projectionContext: parseProjectionContext(result.projectionContext),
		};
	}
	const transitioning = {
		state: "transitioning",
		agentId: expectedAgentId,
		operationId: result.operationId,
		stage: result.stage,
		journalRevision: result.journalRevision,
		targetInteractionProfile: result.targetInteractionProfile,
		targetExecutionProfile: executionProfile,
		...common,
	} as const;
	if (agentRuntimeWakeTarget(result)) {
		const restingSinceMs = agentRuntimeRestingSinceMs(result);
		return {
			...transitioning,
			state: "dormant",
			stage: "source_stopped",
			...(restingSinceMs === undefined ? {} : { restingSinceMs }),
			...(isDureProviderConversationRefV1(result.providerConversationRef)
				? { providerConversationRef: result.providerConversationRef }
				: {}),
			projectionContext: parseProjectionContext(result.projectionContext),
		};
	}
	const held = agentRuntimeHeldWake(result);
	return {
		...transitioning,
		...(held && { conversationHolderSessionId: held.sessionId }),
		...(held?.holder && { conversationHolder: held.holder }),
		projectionContext: parseProjectionContext(result.projectionContext),
	};
}

/** The change a stable projection says its agent keeps for its rest
 * (#3902). One this build can't read is shown as none. */
function atRestOf(result: Record<string, unknown>) {
	const atRest = parseAgentRuntimeAtRest(result.atRest);
	return atRest ? { atRest } : {};
}

function parseTransitionIntentResult<
	Candidate extends DureAgentRuntimeRepairCandidateV1,
>(
	result: Record<string, unknown>,
	required: Candidate,
	backend: DureBackendIdentity,
	routeAuthority: DureBackendRouteAuthorityV1,
): Candidate & DureAgentRuntimeIntentSelectionV1 {
	const sourceExecutionProfile = parseAgentExecutionProfileV1(
		result.sourceExecutionProfile,
	);
	const targetExecutionProfile = parseAgentExecutionProfileV1(
		result.targetExecutionProfile,
	);
	const sourceLaunchSelection = parseInspectedLaunchSelection(
		result.sourceLaunchSelection,
	);
	const targetLaunchSelection = parseInspectedLaunchSelection(
		result.targetLaunchSelection,
	);
	const failure = record(result.targetFailure);
	if (
		!requiredFields(
			result,
			[
				"state",
				"schemaVersion",
				"agentId",
				"operationId",
				"journalRevision",
				"sourceSelectionRevision",
				"sourceInteractionProfile",
				"sourceExecutionProfile",
				"sourceLaunchSelection",
				"targetInteractionProfile",
				"targetExecutionProfile",
				"targetLaunchSelection",
			],
			...(required.state === "repair_required" ? ["targetFailure"] : []),
		) ||
		result.state !==
			(required.state === "repair_required" ? "repair_required" : "admitted") ||
		result.schemaVersion !== 1 ||
		result.agentId !== required.agentId ||
		result.operationId !== required.operationId ||
		result.journalRevision !== required.journalRevision ||
		!positiveInteger(result.sourceSelectionRevision) ||
		(result.sourceInteractionProfile !== "native_cli" &&
			result.sourceInteractionProfile !== "structured_protocol") ||
		!sourceExecutionProfile ||
		!targetExecutionProfile ||
		!sourceLaunchSelection ||
		!targetLaunchSelection ||
		result.targetInteractionProfile !== required.targetInteractionProfile ||
		!sameAgentExecutionProfileV1(
			targetExecutionProfile,
			required.targetExecutionProfile,
		) ||
		(required.state === "repair_required" &&
			(!failure ||
				!requiredFields(failure, ["kind", "providerCode"]) ||
				failure.kind !== required.failureKind ||
				failure.providerCode !== required.providerCode))
	) {
		throw contractError();
	}
	const move = record(result.workspaceMovePlan);
	const movement = record(move?.workspaceMove);
	const project = record(movement?.targetProject);
	if (
		result.workspaceMovePlan !== undefined &&
		(typeof project?.projectId !== "string" ||
			!isAgentProjectMovePlan(move, required.agentId, project.projectId) ||
			move?.operationId !== required.operationId ||
			record(move?.source)?.revision !== result.sourceSelectionRevision)
	)
		throw contractError();
	const selection: DureAgentRuntimeIntentSelectionV1 = {
		...(move ? { workspaceMovePlan: move as AgentProjectMovePlan } : {}),
		sourceSelectionRevision: result.sourceSelectionRevision,
		sourceInteractionProfile: result.sourceInteractionProfile,
		sourceExecutionProfile,
		sourceLaunchSelection,
		targetLaunchSelection,
	};
	return Object.assign({}, required, selection, {
		backend,
		routeAuthority,
		targetExecutionProfile,
	});
}

export function createDureAgentRuntimeClient(options?: {
	profileId?: string;
	invokeCommand?: DureBackendInvoke;
}): DureAgentRuntimeClient {
	const backendProfileId = options?.profileId ?? "local";
	if (!isDureBackendProfileIdV1(backendProfileId)) throw contractError();
	const authority = new DureBackendAuthorityFence();
	const backendRequest = createDureBackendRequester({
		profileId: backendProfileId,
		invokeCommand: options?.invokeCommand,
		invalidResponseCode: "agent_runtime_transition_response_invalid",
		invalidResponseMessage: "agents.runtime.switchFailed",
		backendChangedCode: "agent_runtime_transition_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_runtime_transition_transport_failed",
		requestFailedMessage: "agents.runtime.switchFailed",
		authority,
	});
	const stopRequest = createDureBackendRequester({
		profileId: backendProfileId,
		invokeCommand: options?.invokeCommand,
		invalidResponseCode: "agent_runtime_stop_response_invalid",
		invalidResponseMessage: "agents.remove.cleanupUnsafe",
		backendChangedCode: "agent_runtime_stop_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_runtime_stop_transport_failed",
		requestFailedMessage: "agents.remove.cleanupUnsafe",
		authority,
	});
	async function closeRuntime(
		operation: "agent_runtime.stop" | "agent_runtime.remove",
		agentId: string,
		routeAuthority: DureBackendRouteAuthorityV1,
		stopCaller?: DureAgentStopCallerV1,
	): Promise<void> {
		if (
			!isDureDomainIdV1(agentId) ||
			routeAuthority.profileId !== backendProfileId
		) {
			throw new DureBackendRequestError(
				"agent_runtime_stop_request_invalid",
				t("agents.remove.cleanupUnsafe"),
				{ kind: "contract" },
			);
		}
		const response = await withAgentStopCaller(stopCaller, (caller) =>
			stopRequest(
				operation,
				{ schemaVersion: 1, agentId, ...caller },
				{ kind: "exact", authority: routeAuthority },
			),
		);
		if (
			!requiredFields(response.result, ["schemaVersion", "stopped"]) ||
			response.result.schemaVersion !== 1 ||
			response.result.stopped !== true
		) {
			throw new DureBackendRequestError(
				"agent_runtime_stop_response_invalid",
				t("agents.remove.cleanupUnsafe"),
				{ kind: "contract" },
			);
		}
	}

	/** Checks one change and sends it. With `atRest` the backend may answer
	 * that it waits, so its caller reads the answer. */
	async function sendTransition(
		{
			agentId,
			targetInteractionProfile,
			expectedSourceRevision,
			expectedOperationId,
			expectedJournalRevision,
			targetExecutionProfile,
			targetLaunchSelection,
			targetProviderId,
			sourceStopPolicy = "preserve",
			shareConversations,
			projectAccountsOverride,
			routeAuthority,
		}: DureAgentRuntimeTransitionRequestV1,
		atRest?: { readonly replaces?: string; readonly goesOn?: true },
	) {
		if (
			(targetProviderId !== undefined && !provider(targetProviderId)) ||
			!isDureDomainIdV1(agentId) ||
			(expectedSourceRevision !== undefined &&
				!positiveInteger(expectedSourceRevision)) ||
			(expectedOperationId !== undefined &&
				!isDureDomainIdV1(expectedOperationId)) ||
			(expectedJournalRevision !== undefined &&
				(expectedOperationId === undefined ||
					!positiveInteger(expectedJournalRevision))) ||
			routeAuthority.profileId !== backendProfileId
		) {
			throw contractError();
		}
		if (
			targetExecutionProfile?.kind === "credential_reference" &&
			targetExecutionProfile.credential_generation === null
		) {
			throw contractError();
		}
		if (
			targetLaunchSelection &&
			((targetLaunchSelection.model !== null &&
				!isProviderModelSelection(targetLaunchSelection.model)) ||
				(targetLaunchSelection.effort !== null &&
					!isProviderEffortSelection(targetLaunchSelection.effort)))
		) {
			throw contractError();
		}
		if (sourceStopPolicy !== "preserve" && sourceStopPolicy !== "discard") {
			throw contractError();
		}
		return backendRequest(
			"agent_runtime.transition",
			agentRuntimeTransitionBody({
				agentId,
				targetInteractionProfile,
				expectedSourceRevision,
				expectedOperationId,
				expectedJournalRevision,
				sourceStopPolicy,
				shareConversations,
				targetExecutionProfile,
				targetLaunchSelection,
				targetProviderId,
				...(projectAccountsOverride ? { projectAccountsOverride } : {}),
				...(atRest ? { atRest } : {}),
			}),
			{ kind: "exact", authority: routeAuthority },
		).catch((error: unknown) => {
			throw normalizeTransitionError(error);
		});
	}

	return {
		...createRuntimeObservationClient({
			profileId: backendProfileId,
			request: backendRequest,
			invalid: contractError,
			normalizeError: normalizeTransitionError,
			parse: (response, agentId) =>
				parseInspectResult(
					response.result,
					agentId,
					response.backend,
					response.routeAuthority,
				),
		}),
		async inspectTransitionIntent(required) {
			if (
				(required.state !== "repair_required" &&
					!(
						required.state === "transitioning" && required.stage === "admitted"
					)) ||
				required.backendProfileId !== backendProfileId ||
				required.routeAuthority.profileId !== backendProfileId ||
				!isDureDomainIdV1(required.agentId) ||
				!isDureDomainIdV1(required.operationId) ||
				!positiveInteger(required.journalRevision)
			) {
				throw contractError();
			}
			const response = await backendRequest(
				"agent_runtime.repair_intent.inspect.v1",
				{
					schemaVersion: 1,
					agentId: required.agentId,
					operationId: required.operationId,
					expectedJournalRevision: required.journalRevision,
				},
				{ kind: "exact", authority: required.routeAuthority },
			);
			return parseTransitionIntentResult(
				response.result,
				required,
				response.backend,
				response.routeAuthority,
			);
		},
		async transition(request) {
			const response = await sendTransition(request);
			return parseTransitionResult(
				response.result,
				request.agentId,
				request.targetInteractionProfile,
				response.backend,
				response.routeAuthority,
			);
		},
		async transitionAtRest(request) {
			if (
				(request.sourceStopPolicy ?? "preserve") !== "preserve" ||
				request.expectedSourceRevision === undefined ||
				request.expectedOperationId !== undefined
			) {
				throw contractError();
			}
			const response = await sendTransition(request, request.atRest);
			const waiting = parseAgentRuntimeWaitingEnvelope(response.result);
			if (waiting) {
				return {
					kind: "waits",
					...waiting,
					routeAuthority: response.routeAuthority,
				};
			}
			return {
				kind: "applied",
				result: parseTransitionResult(
					response.result,
					request.agentId,
					request.targetInteractionProfile,
					response.backend,
					response.routeAuthority,
				),
			};
		},
		async reconcileNativeRehost(request) {
			// A completed operation carries its own target in the Hmux journal.
			const named = "sourceSessionId" in request;
			if (
				!isDureDomainIdV1(request.agentId) ||
				!isDureDomainIdV1(request.operationId) ||
				request.routeAuthority.profileId !== backendProfileId ||
				(named
					? !isDureDomainIdV1(request.sourceSessionId) || !isDureDomainIdV1(request.sourceWorkspaceId)
					: request.targetCredential.kind === "credential_reference" &&
						!isAgentCredentialReferenceV1(request.targetCredential.referenceId))
			) {
				throw contractError();
			}
			const response = await backendRequest(
				"agent_runtime.native_rehost.reconcile",
				{
					schemaVersion: 1,
					agentId: request.agentId,
					operationId: request.operationId,
					...(named
						? {
								sourceSessionId: request.sourceSessionId,
								sourceWorkspaceId: request.sourceWorkspaceId,
							}
						: {
								providerId: request.providerId,
								targetCredential: request.targetCredential,
								source: request.source,
								target: request.target,
							}),
				},
				{ kind: "exact", authority: request.routeAuthority },
			);
			return parseTransitionResult(
				response.result,
				request.agentId,
				"native_cli",
				response.backend,
				response.routeAuthority,
				false,
			);
		},
		async publishNativeResume(request) {
			if (
				!isDureDomainIdV1(request.agentId) ||
				!isDureDomainIdV1(request.operationId) ||
				!isDureDomainIdV1(request.launchIdempotencyKey) ||
				!isDureDomainIdV1(request.providerConversationRef) ||
				request.routeAuthority.profileId !== backendProfileId ||
				(request.targetCredential.kind === "credential_reference" &&
					!isAgentCredentialReferenceV1(request.targetCredential.referenceId))
			) {
				throw contractError();
			}
			const response = await backendRequest(
				"agent_runtime.native_resume.publish",
				{
					schemaVersion: 1,
					agentId: request.agentId,
					operationId: request.operationId,
					providerId: request.providerId,
					targetCredential: request.targetCredential,
					providerConversationRef: request.providerConversationRef,
					permissionMode: request.permissionMode,
					launchIdempotencyKey: request.launchIdempotencyKey,
					target: request.target,
				},
				{ kind: "exact", authority: request.routeAuthority },
			);
			return parseTransitionResult(
				response.result,
				request.agentId,
				"native_cli",
				response.backend,
				response.routeAuthority,
				false,
			);
		},
		stop: (agentId, routeAuthority) =>
			closeRuntime("agent_runtime.stop", agentId, routeAuthority),
		remove: (agentId, routeAuthority, stopCaller) =>
			closeRuntime("agent_runtime.remove", agentId, routeAuthority, stopCaller),
	};
}
