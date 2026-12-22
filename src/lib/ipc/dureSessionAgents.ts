// Resolve a live native session on this computer (#2385), or look up a Run
// on the backend that reported its Agent. The Host owns session liveness.
import { isDureDomainIdV1 } from "../../../cli/lib/contracts/protocol-identity.mjs";
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { t } from "@/lib/i18n";
import { asRecord } from "@/lib/payloadGuards";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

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

/** Only a Run recorded on the same backend generation can supply launch facts. */
export async function readAgentRun(
	agentId: string,
	authority: DureBackendRouteAuthorityV1,
): Promise<{ operationId: string } | undefined> {
	const { result } = await requester(authority.profileId)(
		"agent_spawn.list",
		{ schemaVersion: 1, selector: agentId },
		{ kind: "exact", authority },
	);
	const runs = asRecord(result)?.runs;
	if (!Array.isArray(runs)) throw invalidResponse();
	const run = runs.map(asRecord).find((entry) => entry?.agentId === agentId);
	if (!run) return undefined;
	const { operationId } = run;
	if (!isDureDomainIdV1(operationId)) throw invalidResponse();
	return { operationId };
}
