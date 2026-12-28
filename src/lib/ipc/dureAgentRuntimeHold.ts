import { createDureBackendRequester, type DureBackendInvoke } from "./dureBackend";

/** Reads what holds the change that waits for `agentId`'s rest: the busy
 * reason now, which its backend alone knows. None when nothing it can name
 * holds it. A read: it never applies the change. */
export async function readAgentRuntimeHold(
	profileId: string,
	agentId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<string | undefined> {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_runtime_transition_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_runtime_hold_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_runtime_hold_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const { result } = await request(
		"agent_runtime.at_rest.inspect",
		{ schemaVersion: 1, agentId },
		{ kind: "complete_selected_snapshot" },
	);
	return typeof result.reasonCode === "string" ? result.reasonCode : undefined;
}
