import {
	parseAgentExecutionProfileV1,
	parseAgentInteractionBindingV1,
} from "@/lib/agents/chat/agentConversationContract";
import { asRecord } from "@/lib/payloadGuards";
import { validWorktree } from "../../../cli/lib/contracts/agent-spawn-worktree.mjs";
import {
	createRunRequester,
	invalidRunReceipt,
	nativeRunEvidence,
	runWorktreeEvidence,
} from "./dureAgentRun";
import type { ParsedWorktree } from "./dureAgentRunWorktree";
import { isProviderPermissionMode } from "./dureAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";
import { isDureDomainIdV1 } from "./dureProtocolIdentity";

/** Only a Run recorded on the same backend generation can supply launch facts. */
export async function readAgentRun(
	agentId: string,
	authority: DureBackendRouteAuthorityV1,
): Promise<{ operationId: string } | undefined> {
	const { result } = await createRunRequester()(
		"agent_spawn.list",
		{ schemaVersion: 1, selector: agentId },
		{ kind: "exact", authority },
	);
	const runs = asRecord(result)?.runs;
	if (!Array.isArray(runs)) throw invalidRunReceipt();
	const run = runs.map(asRecord).find((entry) => entry?.agentId === agentId);
	if (!run) return undefined;
	const { operationId } = run;
	if (!isDureDomainIdV1(operationId)) throw invalidRunReceipt();
	return { operationId };
}

function structuredLaunchSessionId(
	completed: unknown[],
	agentId: string,
	providerId: string,
): string | undefined {
	const stage = asRecord(completed[1]);
	const evidence = asRecord(stage?.evidence);
	if (
		stage?.stage !== "structured_launch" ||
		evidence?.stage !== "structured_launch" ||
		evidence.binding === undefined
	) {
		return undefined;
	}
	const binding = parseAgentInteractionBindingV1(evidence.binding);
	if (!binding || binding.agentId !== agentId || binding.providerId !== providerId) {
		throw invalidRunReceipt();
	}
	return binding.interactionSessionId;
}

/** Read only the launch facts the current runtime cannot supply, on the
 * same backend generation that reported the Agent: what `dure run` presents
 * a Run with (its name, project, workspace, parent and start), and for a
 * terminal Run the Session and generation it launched. */
export async function readRunLaunch(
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
	const executionProfile =
		request?.executionProfile === undefined
			? undefined
			: parseAgentExecutionProfileV1(request.executionProfile);
	if (
		result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		receipt.operationId !== operationId ||
		plan?.operationId !== operationId ||
		plan.agentId !== agentId ||
		!isDureDomainIdV1(plan.workspaceId) ||
		target?.backendId !== authority.backend.id ||
		!launch ||
		(launch.interactionProfile === "native_cli"
			? !isDureDomainIdV1(launch.sessionId)
			: launch.interactionProfile !== "structured_protocol") ||
		!Array.isArray(completed) ||
		!request ||
		typeof request.agentName !== "string" ||
		!isDureDomainIdV1(request.providerId) ||
		(request.executionProfile !== undefined && !executionProfile) ||
		!validWorktree(request.worktree)
	)
		throw invalidRunReceipt();
	const identity = {
		operationId,
		workspaceId: plan.workspaceId,
		providerId: request.providerId,
	};
	const facts = {
		...identity,
		agentId,
		agentName: request.agentName as string,
		projectId: target.projectId,
		...(executionProfile ? { executionProfile } : {}),
		...(isProviderPermissionMode(request.permissionMode) ? { permissionMode: request.permissionMode } : {}),
		parent: request.parentAgent ?? request.parent ?? undefined,
		// Only the starting computer can resolve this link to a local lead.
		...(asRecord(request.parentClient) ? { hasClientParent: true } : {}),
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
	if (launch.interactionProfile === "native_cli") {
		return {
			interactionProfile: "native_cli" as const,
			...facts,
			...nativeRunEvidence(completed, identity, launch.sessionId as string),
		};
	}
	const interactionSessionId = structuredLaunchSessionId(
		completed,
		agentId,
		request.providerId,
	);
	return {
		interactionProfile: "structured_protocol" as const,
		...facts,
		...(interactionSessionId ? { interactionSessionId } : {}),
	};
}
