// Which Agents this computer's backend binds to a live native session, and the
// Run that started one. The app asks when Hmux names a session that its own
// Agent list does not have (#2385). Identity only: the Host stays the authority
// on whether the session lives.
import { validWorktree } from "../../../cli/lib/contracts/agent-spawn-worktree.mjs";
import { nativeRunEvidence, runWorktreeEvidence } from "./dureAgentRun";
import type { ParsedWorktree } from "./dureAgentRunWorktree";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";
import { isDureDomainIdV1 } from "../../../cli/lib/contracts/protocol-identity.mjs";
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { t } from "@/lib/i18n";
import { asRecord } from "@/lib/payloadGuards";

const requester = (profileId = "local") =>
	createDureBackendRequester({
		profileId,
		invalidResponseCode: "session_agents_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "session_agents_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "session_agents_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});

const invalidResponse = () =>
	new DureBackendRequestError(
		"session_agents_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);

/** The one Agent whose binding names this session, or undefined when none or
 * several do: then nobody can say whose it is. */
export async function readSessionAgentId(
	sessionId: string,
	workspaceId: string,
): Promise<string | undefined> {
	const { result } = await requester()(
		"agent_runtime.native_session.resolve.v1",
		{ schemaVersion: 1, sessionId, workspaceId },
	);
	const answer = asRecord(result);
	if (
		answer?.schemaVersion !== 1 ||
		answer.sessionId !== sessionId ||
		!Array.isArray(answer.agents)
	) {
		throw invalidResponse();
	}
	const ids = answer.agents.map((agent) => asRecord(agent)?.agentId);
	if (!ids.every(isDureDomainIdV1)) throw invalidResponse();
	return answer.complete === true && ids.length === 1 ? ids[0] : undefined;
}

/** The Run that started an Agent. An Agent the app launched has none. */
export async function readAgentRun(
	agentId: string,
): Promise<{ operationId: string; name: string; sessionId?: string } | undefined> {
	const { result } = await requester()("agent_spawn.list", {
		schemaVersion: 1,
		selector: agentId,
	});
	const runs = asRecord(result)?.runs;
	if (!Array.isArray(runs)) throw invalidResponse();
	const run = runs.map(asRecord).find((entry) => entry?.agentId === agentId);
	if (!run) return undefined;
	const { operationId, name, sessionId } = run;
	if (!isDureDomainIdV1(operationId) || typeof name !== "string") {
		throw invalidResponse();
	}
	return {
		operationId,
		name,
		...(typeof sessionId === "string" ? { sessionId } : {}),
	};
}

/** Read only the launch facts the current runtime cannot supply, on the
 * same backend generation that reported the Agent. */
export async function readNativeRunLaunch(
	authority: DureBackendRouteAuthorityV1,
	agentId: string,
	operationId: string,
) {
	const { result } = await requester(authority.profileId)(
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
		throw invalidResponse();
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
