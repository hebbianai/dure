import { createDureBackendRequester, type DureBackendInvoke, type DureBackendOperation, DureBackendRequestError } from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

/** Agent switches shared with the CLI. Read a fresh snapshot and send the
 * choice only to the generation that answered for this agent. */
export function createAgentSwitchClient<T>(
	profileId: string,
	invokeCommand: DureBackendInvoke | undefined,
	choice: {
		get: DureBackendOperation;
		set: DureBackendOperation;
		field: string;
		code: string;
		answer(value: boolean, authority: DureBackendRouteAuthorityV1, result: Record<string, unknown>): T;
	},
) {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_runtime_transition_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: `${choice.code}_backend_changed`,
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: `${choice.code}_transport_failed`,
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	async function ask(agentId: string, write?: { value: boolean; authority: DureBackendRouteAuthorityV1 }) {
		const { result, routeAuthority } = await request(
			write ? choice.set : choice.get,
			{ schemaVersion: 1, agentId, ...(write && { [choice.field]: write.value }) },
			write ? { kind: "exact", authority: write.authority } : { kind: "complete_selected_snapshot" },
		);
		const value = result[choice.field];
		if (
			routeAuthority.profileId !== profileId ||
			result.agentId !== agentId ||
			typeof value !== "boolean" ||
			(write && value !== write.value)
		) {
			throw new DureBackendRequestError("agent_runtime_transition_response_invalid", "ipc.dureRun.invalidResponse", { kind: "contract" });
		}
		return choice.answer(value, routeAuthority, result);
	}
	return {
		get: (agentId: string) => ask(agentId),
		set: (agentId: string, value: boolean, authority: DureBackendRouteAuthorityV1) => ask(agentId, { value, authority }),
	};
}
