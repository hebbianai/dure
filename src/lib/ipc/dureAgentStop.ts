import {
	type CanonicalAgentStopReceiptV1,
	canonicalAgentStopApplyRevisionV1,
	parseCanonicalAgentStopResultV1,
} from "@/lib/agents/canonicalAgentStopLifecycle";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendAuthorityFence,
	type DureBackendInvoke,
	DureBackendRequestError,
	type DureBackendResponse,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	isDureBackendProfileIdV1,
	isDureDomainIdV1,
} from "@/lib/ipc/dureProtocolIdentity";

const STOP_CALLER_CAPABILITY = "agent_runtime.stop.caller.v1";

export type DureAgentStopCallerV1 =
	| {
			readonly caller:
				| { readonly agentId: string }
				| {
						readonly session: {
							readonly sessionId: string;
							readonly workspaceId: string;
						};
				  };
	  }
	| {
			readonly callerClient: {
				readonly clientId: string;
				readonly agentId: string;
			};
	  };

/** Only a backend that refused the caller capability may be retried without it. */
export async function withAgentStopCaller(
	caller: DureAgentStopCallerV1 | undefined,
	send: (caller?: DureAgentStopCallerV1) => Promise<DureBackendResponse>,
) {
	try {
		return await send(caller);
	} catch (error) {
		if (!caller || !dureBackendCapabilityMissing(error, STOP_CALLER_CAPABILITY)) {
			throw error;
		}
		return send();
	}
}

interface DureAgentStopObservationV1 {
	readonly receipt: CanonicalAgentStopReceiptV1 | null;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

export interface DureAgentStopClient {
	status(spawnOperationId: string): Promise<DureAgentStopObservationV1>;
	preview(
		spawnOperationId: string,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<CanonicalAgentStopReceiptV1>;
	apply(
		receipt: CanonicalAgentStopReceiptV1,
		routeAuthority: DureBackendRouteAuthorityV1,
		stopCaller?: DureAgentStopCallerV1,
	): Promise<CanonicalAgentStopReceiptV1>;
}

function contractError(code = "agent_dispatch_stop_response_invalid") {
	return new DureBackendRequestError(code, t("agents.remove.cleanupUnsafe"), {
		kind: "contract",
	});
}

function parsedReceipt(
	value: unknown,
	spawnOperationId: string,
): CanonicalAgentStopReceiptV1 | null {
	const receipt = parseCanonicalAgentStopResultV1(value, spawnOperationId);
	if (receipt === undefined) throw contractError();
	return receipt;
}

/** The backend fenced the apply by plan token and journal revision, so its
 * answer is authoritative: an unusual echo never strands a stop that ran. */
function appliedReceipt(
	value: unknown,
	expected: CanonicalAgentStopReceiptV1,
): CanonicalAgentStopReceiptV1 {
	return parsedReceipt(value, expected.spawnOperationId) ?? expected;
}

function expectedApplyRevision(receipt: CanonicalAgentStopReceiptV1): number {
	const revision = canonicalAgentStopApplyRevisionV1(receipt);
	if (revision === null) {
		throw contractError("agent_dispatch_stop_not_applicable");
	}
	return revision;
}

export function createDureAgentStopClient(options: {
	profileId: string;
	invokeCommand?: DureBackendInvoke;
}): DureAgentStopClient {
	if (!isDureBackendProfileIdV1(options.profileId)) throw contractError();
	const authority = new DureBackendAuthorityFence();
	const backendRequest = createDureBackendRequester({
		profileId: options.profileId,
		invokeCommand: options.invokeCommand,
		invalidResponseCode: "agent_dispatch_stop_response_invalid",
		invalidResponseMessage: "agents.remove.cleanupUnsafe",
		backendChangedCode: "agent_dispatch_stop_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_dispatch_stop_transport_failed",
		requestFailedMessage: "agents.remove.cleanupUnsafe",
		authority,
	});

	return {
		async status(spawnOperationId) {
			if (!isDureDomainIdV1(spawnOperationId)) throw contractError();
			const response = await backendRequest(
				"dispatch.stop.status",
				{ schemaVersion: 1, spawnOperationId },
				{ kind: "complete_selected_snapshot" },
			);
			return {
				receipt: parsedReceipt(response.result, spawnOperationId),
				routeAuthority: response.routeAuthority,
			};
		},
		async preview(spawnOperationId, routeAuthority) {
			if (
				!isDureDomainIdV1(spawnOperationId) ||
				routeAuthority.profileId !== options.profileId
			) {
				throw contractError("agent_dispatch_stop_request_invalid");
			}
			const response = await backendRequest(
				"dispatch.stop.preview",
				{
					schemaVersion: 1,
					spawnOperationId,
					workspaceDisposition: "preserve",
				},
				{ kind: "exact", authority: routeAuthority },
			);
			const receipt = parsedReceipt(response.result, spawnOperationId);
			if (receipt?.workspaceDisposition !== "preserve") {
				throw contractError();
			}
			return receipt;
		},
		async apply(receipt, routeAuthority, stopCaller) {
			if (routeAuthority.profileId !== options.profileId) {
				throw contractError("agent_dispatch_stop_request_invalid");
			}
			const body = {
				schemaVersion: 1,
				operationId: receipt.operationId,
				planToken: receipt.planToken,
				expectedJournalRevision: expectedApplyRevision(receipt),
			};
			const response = await withAgentStopCaller(stopCaller, (caller) =>
				backendRequest(
					"dispatch.stop.apply",
					{ ...body, ...caller },
					{ kind: "exact", authority: routeAuthority },
				),
			);
			return appliedReceipt(response.result, receipt);
		},
	};
}
