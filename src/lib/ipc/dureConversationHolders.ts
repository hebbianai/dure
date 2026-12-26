// Which Agents of a backend have a provider conversation as their current one
// (#4193): what the CLI asks before it continues one (conversation-holders.mjs).
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { readAgentRun, readRunLaunch } from "@/lib/ipc/dureRunLaunch";
import { asRecord } from "@/lib/payloadGuards";
import type { Provider } from "@/types";

export interface ConversationHolderV1 {
	readonly agentId: string;
	/** The terminal session it is bound to; null for a Chat, or an Agent at rest
	 * or in the middle of a change. */
	readonly session: { sessionId: string; workspaceId: string } | null;
	/** Whether the backend stopped that session. One that exited by itself isn't
	 * known here. */
	readonly ended: boolean;
}

export async function readConversationHolders(input: {
	providerId: Provider;
	conversationId: string;
	backendProfileId: string;
}): Promise<{
	agents: readonly ConversationHolderV1[];
	routeAuthority: DureBackendRouteAuthorityV1;
}> {
	const request = createDureBackendRequester({
		profileId: input.backendProfileId,
		invalidResponseCode: "conversation_holders_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "conversation_holders_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "conversation_holders_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const { result, routeAuthority } = await request(
		"agent_runtime.conversation.resolve.v1",
		{
			schemaVersion: 1,
			providerId: input.providerId,
			providerConversationRef: input.conversationId,
		},
	);
	const { agents } = result;
	if (!Array.isArray(agents) || !agents.every(isHolder)) {
		throw new DureBackendRequestError(
			"conversation_holders_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	}
	return { agents, routeAuthority };
}

function isHolder(value: unknown): value is ConversationHolderV1 {
	const holder = asRecord(value);
	const session = asRecord(holder?.session);
	return (
		isDureDomainIdV1(holder?.agentId) &&
		typeof holder?.ended === "boolean" &&
		(holder.session === null ||
			(isDureDomainIdV1(session?.sessionId) &&
				isDureDomainIdV1(session?.workspaceId)))
	);
}

/** What the Run that started the Agent called it, on the backend that named
 * it. Undefined for one no Run started. */
export async function readConversationHolderName(
	agentId: string,
	authority: DureBackendRouteAuthorityV1,
): Promise<string | undefined> {
	const run = await readAgentRun(agentId, authority);
	if (!run) return undefined;
	const { agentName } = await readRunLaunch(authority, agentId, run.operationId);
	return agentName.trim() || undefined;
}
