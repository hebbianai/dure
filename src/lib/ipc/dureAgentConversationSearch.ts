import { invoke } from "@tauri-apps/api/core";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendAuthorityFence,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import {
	hasOnlyKeys,
	nonNegativeInteger,
	positiveInteger,
	asRecord as record,
} from "@/lib/payloadGuards";

const SEARCH_OPERATION = "agent_conversation.search";
const SEARCH_CAPABILITY = "agent_conversation.search.v1";
const DOMAIN_ID = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
const MAX_HITS = 100;
const MAX_EXCERPT_LENGTH = 2_048;

export interface AgentConversationSearchTargetV1 {
	readonly interactionSessionId: string;
	readonly agentId: string;
}

export interface AgentConversationSearchRequestV1 {
	readonly query: string;
	readonly targets: readonly AgentConversationSearchTargetV1[];
	readonly limit?: number;
}

export interface AgentConversationSearchHitV1 {
	readonly interactionSessionId: string;
	readonly agentId: string;
	readonly providerId: string;
	readonly timelineEpoch: string;
	readonly sequence: number;
	readonly itemId: string;
	readonly role: "user" | "assistant";
	readonly excerpt: string;
	readonly exactPhrase: boolean;
	readonly createdAtMs: number;
}

export interface AgentConversationSearchResultV1 {
	readonly hits: readonly AgentConversationSearchHitV1[];
	readonly truncated: boolean;
	readonly incompleteSessionIds: readonly string[];
	readonly unsearchedSessionIds: readonly string[];
}

export type AgentConversationSearchOutcomeV1 =
	| { readonly kind: "ok"; readonly result: AgentConversationSearchResultV1 }
	| { readonly kind: "unsupported" }
	| { readonly kind: "unreachable"; readonly message: string };

function isDomainId(value: unknown): value is string {
	return typeof value === "string" && DOMAIN_ID.test(value);
}

function parseSessionIdList(value: unknown): string[] | undefined {
	if (!Array.isArray(value) || value.length > 1_000) return undefined;
	const ids: string[] = [];
	for (const entry of value) {
		if (!isDomainId(entry)) return undefined;
		ids.push(entry);
	}
	return ids;
}

function parseHit(value: unknown): AgentConversationSearchHitV1 | undefined {
	const hit = record(value);
	if (
		!hit ||
		!hasOnlyKeys(hit, [
			"interactionSessionId",
			"agentId",
			"providerId",
			"timelineEpoch",
			"sequence",
			"itemId",
			"role",
			"excerpt",
			"exactPhrase",
			"createdAtMs",
		]) ||
		!isDomainId(hit.interactionSessionId) ||
		!isDomainId(hit.agentId) ||
		!isDomainId(hit.providerId) ||
		!isDomainId(hit.timelineEpoch) ||
		!positiveInteger(hit.sequence) ||
		!isDomainId(hit.itemId) ||
		(hit.role !== "user" && hit.role !== "assistant") ||
		typeof hit.excerpt !== "string" ||
		hit.excerpt.length > MAX_EXCERPT_LENGTH ||
		typeof hit.exactPhrase !== "boolean" ||
		!nonNegativeInteger(hit.createdAtMs)
	) {
		return undefined;
	}
	return {
		interactionSessionId: hit.interactionSessionId,
		agentId: hit.agentId,
		providerId: hit.providerId,
		timelineEpoch: hit.timelineEpoch,
		sequence: hit.sequence,
		itemId: hit.itemId,
		role: hit.role,
		excerpt: hit.excerpt,
		exactPhrase: hit.exactPhrase,
		createdAtMs: hit.createdAtMs,
	};
}

export function parseAgentConversationSearchResultV1(
	value: unknown,
): AgentConversationSearchResultV1 | undefined {
	const payload = record(value);
	if (
		!payload ||
		!hasOnlyKeys(payload, [
			"schemaVersion",
			"hits",
			"truncated",
			"incompleteSessionIds",
			"unsearchedSessionIds",
		]) ||
		payload.schemaVersion !== 1 ||
		!Array.isArray(payload.hits) ||
		payload.hits.length > MAX_HITS ||
		typeof payload.truncated !== "boolean"
	) {
		return undefined;
	}
	const incompleteSessionIds = parseSessionIdList(payload.incompleteSessionIds);
	const unsearchedSessionIds = parseSessionIdList(payload.unsearchedSessionIds);
	if (!incompleteSessionIds || !unsearchedSessionIds) return undefined;
	const hits: AgentConversationSearchHitV1[] = [];
	for (const entry of payload.hits) {
		const parsed = parseHit(entry);
		if (!parsed) return undefined;
		hits.push(parsed);
	}
	return {
		hits,
		truncated: payload.truncated,
		incompleteSessionIds,
		unsearchedSessionIds,
	};
}

/** Searches retained Chat prompts and replies on one Dure backend profile,
 * strictly read-only. Returns a typed outcome so an offline or older backend
 * is reported clearly without discarding hits from other computers. */
export async function searchDureAgentConversations(
	profileId: string,
	request: AgentConversationSearchRequestV1,
	invokeCommand: DureBackendInvoke = (command, args) => invoke(command, args),
): Promise<AgentConversationSearchOutcomeV1> {
	const trimmed = request.query.trim();
	if (!trimmed || request.targets.length === 0) {
		return {
			kind: "ok",
			result: {
				hits: [],
				truncated: false,
				incompleteSessionIds: [],
				unsearchedSessionIds: [],
			},
		};
	}
	const requester = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_conversation_response_invalid",
		invalidResponseMessage: t("ipc.agentConversation.invalidResponse"),
		backendChangedCode: "agent_conversation_backend_changed",
		backendChangedMessage: t("ipc.dureBackend.generationChanged"),
		requestFailedCode: "agent_conversation_transport_failed",
		requestFailedMessage: t("ipc.agentConversation.requestFailed"),
		authority: new DureBackendAuthorityFence(),
	});
	try {
		const response = await requester(
			SEARCH_OPERATION,
			{
				schemaVersion: 1,
				query: trimmed,
				targets: request.targets.map(({ interactionSessionId, agentId }) => ({
					interactionSessionId,
					agentId,
				})),
				limit: Math.max(1, Math.min(MAX_HITS, Math.floor(request.limit ?? 50))),
			},
			{ kind: "complete_selected_snapshot" },
		);
		const parsed = parseAgentConversationSearchResultV1(response.result);
		if (!parsed) {
			return {
				kind: "unreachable",
				message: t("ipc.agentConversation.invalidResponse"),
			};
		}
		return { kind: "ok", result: parsed };
	} catch (error) {
		if (
			dureBackendCapabilityMissing(error, SEARCH_OPERATION) ||
			dureBackendCapabilityMissing(error, SEARCH_CAPABILITY) ||
			dureBackendRefused(error, "backend_expectation_mismatch") ||
			dureBackendRefused(error, "backend_operation_unsupported")
		) {
			return { kind: "unsupported" };
		}
		return {
			kind: "unreachable",
			message: error instanceof Error ? error.message : String(error),
		};
	}
}
