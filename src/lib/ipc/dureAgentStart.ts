import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	createRunRequester,
	type DureAgentRunPermissionOverrideV1,
	invalidRunReceipt,
} from "./dureAgentRun";
import type { DureBackendInvoke } from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

export interface AgentStartRequestV1 extends Record<string, unknown> {
	schemaVersion: 1;
	idempotencyKey: string;
	note: string;
	attachments?: readonly string[];
	place:
		| { kind: "project"; projectId: string }
		| { kind: "folder"; path: string }
		| { kind: "no_project" };
	providerId: string;
	executionProfile?: AgentExecutionProfileV1;
	name?: string;
}

/** The shared New operation, on an exact route. The native operation catalog
 * requires agent_spawn.start.v1 for both calls. No preview/apply fallback or
 * automatic retry: the caller retains the request when its answer is unknown. */
export function createAgentStartClient(invokeCommand?: DureBackendInvoke) {
	const request = createRunRequester(invokeCommand);
	return {
		status(idempotencyKey: string, authority: DureBackendRouteAuthorityV1) {
			return request(
				"agent_spawn.status",
				{ schemaVersion: 1, idempotencyKey, includeStart: true },
				{ kind: "exact", authority },
			);
		},
		start(body: AgentStartRequestV1, authority: DureBackendRouteAuthorityV1) {
			return request("agent_spawn.start", body, {
				kind: "exact",
				authority,
			});
		},
		/** A person's new conversation has no setup command. Only ask for
		 * a suggestion, without sending a note or reserving a login. */
		suggestProvider(
			permissionOverride: DureAgentRunPermissionOverrideV1,
			authority: DureBackendRouteAuthorityV1,
		) {
			return request(
				"agent_spawn.suggest_provider",
				{ schemaVersion: 1, permissionOverride, hasSetupCommand: false },
				{ kind: "exact", authority },
			);
		},
		async suggestName(
			note: string,
			authority: DureBackendRouteAuthorityV1,
		): Promise<string> {
			const call = await request(
				"agent_spawn.suggest_name",
				{ schemaVersion: 1, note },
				{ kind: "exact", authority },
			);
			if (
				call.result.schemaVersion !== 1 ||
				typeof call.result.name !== "string" ||
				!call.result.name.trim()
			)
				throw invalidRunReceipt();
			return call.result.name;
		},
	};
}
