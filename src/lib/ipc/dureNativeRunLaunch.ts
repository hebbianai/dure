import { asRecord } from "@/lib/payloadGuards";
import { validWorktree } from "../../../cli/lib/contracts/agent-spawn-worktree.mjs";
import {
	createRunRequester,
	invalidRunReceipt,
	nativeRunEvidence,
	runWorktreeEvidence,
} from "./dureAgentRun";
import type { ParsedWorktree } from "./dureAgentRunWorktree";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";
import { isDureDomainIdV1 } from "./dureProtocolIdentity";

/** Read only the launch facts the current runtime cannot supply, on the
 * same backend generation that reported the Agent. */
export async function readNativeRunLaunch(
	authority: DureBackendRouteAuthorityV1,
	agentId: string,
	operationId: string,
) {
	const { result } = await createRunRequester()(
		"agent_spawn.status",
		{ schemaVersion: 1, operationId },
		{ kind: "exact", authority },
	);
	const receipt = asRecord(result.receipt);
	const plan = asRecord(receipt?.plan);
	const request = asRecord(plan?.request);
	const launch = asRecord(plan?.launch);
	const completed = receipt?.completed;
	const target = asRecord(plan?.authority);
	if (
		result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		receipt.operationId !== operationId ||
		plan?.operationId !== operationId ||
		plan.agentId !== agentId ||
		!isDureDomainIdV1(plan.workspaceId) ||
		target?.backendId !== authority.backend.id ||
		launch?.interactionProfile !== "native_cli" ||
		!isDureDomainIdV1(launch.sessionId) ||
		!Array.isArray(completed) ||
		!request ||
		!isDureDomainIdV1(request.providerId) ||
		!validWorktree(request.worktree)
	)
		throw invalidRunReceipt();
	const identity = {
		operationId,
		workspaceId: plan.workspaceId,
		providerId: request.providerId,
	};
	return {
		...identity,
		agentId,
		agentName: request.agentName,
		projectId: target.projectId,
		...nativeRunEvidence(completed, identity, launch.sessionId),
		parent: request.parentAgent ?? request.parent ?? undefined,
		startedAtMs: receipt.createdAtMs,
		worktree: runWorktreeEvidence(
			completed,
			{
				workspaceId: plan.workspaceId,
				worktree: request.worktree as ParsedWorktree,
			},
			receipt.checkoutRegistration,
		),
	};
}
