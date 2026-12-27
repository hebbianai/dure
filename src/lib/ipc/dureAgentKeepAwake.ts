import { createDureBackendRequester, type DureBackendInvoke, DureBackendRequestError } from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

export interface AgentKeepAwake {
	readonly keepAwake: boolean;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

/** Whether one Agent stays awake however long it is idle (#3928). Its backend
 * owns the choice, which `dure runs keep-awake` changes too. */
export function createAgentKeepAwakeClient(profileId: string, invokeCommand?: DureBackendInvoke) {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_runtime_transition_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_keep_awake_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_keep_awake_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const ask = async (operation: "agent_runtime.keep_awake.get" | "agent_runtime.keep_awake.set", agentId: string, choice: object, route: Parameters<typeof request>[2]): Promise<AgentKeepAwake> => {
		const { result, routeAuthority } = await request(operation, { schemaVersion: 1, agentId, ...choice }, route);
		if (result.agentId !== agentId || typeof result.keepAwake !== "boolean") {
			throw new DureBackendRequestError("agent_runtime_transition_response_invalid", "ipc.dureRun.invalidResponse", { kind: "contract" });
		}
		return { keepAwake: result.keepAwake, routeAuthority };
	};
	return {
		get: (agentId: string) => ask("agent_runtime.keep_awake.get", agentId, {}, { kind: "complete_selected_snapshot" }),
		/** Goes to the backend generation the choice was read from. */
		set: (agentId: string, keepAwake: boolean, authority: DureBackendRouteAuthorityV1) =>
			ask("agent_runtime.keep_awake.set", agentId, { keepAwake }, { kind: "exact", authority }),
	};
}