import {
	createDureBackendRequester,
	type DureBackendInvoke,
} from "./dureBackend";
import { type Handover, handover } from "./dureAgentLoad";

/** The operation, and the capability of a backend that has handovers. */
export const REDUCE_CONTEXT = "agent_runtime.reduce_context.v1";

export async function reduceAgentContext(
	agentId: string,
	invokeCommand?: DureBackendInvoke,
	episode?: string,
): Promise<Handover | { state: "queued" }> {
	const invalidResponseCode = "agent_load_response_invalid";
	const request = createDureBackendRequester({
		profileId: "local",
		invokeCommand,
		invalidResponseCode,
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_load_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_load_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const action = episode ? "resend" : "handover";
	const { result } = await request(REDUCE_CONTEXT, {
		schemaVersion: 1,
		agentId,
		action,
		...(episode && { episode }),
	});
	if (
		result.schemaVersion !== 1 ||
		result.agentId !== agentId ||
		result.action !== action
	)
		throw new Error(invalidResponseCode);
	if (episode && result.state === "queued") return { state: "queued" };
	const status = handover(result);
	if (episode || !status) throw new Error(invalidResponseCode);
	return status;
}
