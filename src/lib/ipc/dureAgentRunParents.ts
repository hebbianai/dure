import {
	type AgentRunParentV1,
	parseAgentRunParentV1,
} from "@/lib/agents/agentRunParent";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const OPERATION = "agent_spawn.parents";
const CAPABILITY = "agent_spawn.parents.v1";
/** The most Agents one read asks about; the backend refuses more. */
export const AGENT_RUN_PARENTS_BATCH = 128;

/** The backend predates the Run parent read, so asking it again until it is
 * replaced only fails the same way. */
export function agentRunParentsUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, CAPABILITY);
}

/** One answer of the Run registry: each Agent's recorded Run parent, keyed
 * by Agent id, and the Agents whose Run record it could not read now. An
 * Agent in neither has no Run record, or its Run recorded no parent. */
export interface AgentRunParentsReadV1 {
	readonly parents: ReadonlyMap<string, AgentRunParentV1>;
	readonly unread: ReadonlySet<string>;
}

/** Each of these Agents' recorded Run parent, as this backend's Run registry
 * reads it now. A parent Session carries the lead Agent the backend recorded
 * on it. */
export async function readAgentRunParents(
	profileId: string,
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<AgentRunParentsReadV1> {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_spawn_parents_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_spawn_parents_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_spawn_parents_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const response = await request(
		OPERATION,
		{ schemaVersion: 1, agentIds: [...agentIds] },
		{ kind: "complete_selected_snapshot" },
	);
	const read = parseRunParents(response.result, new Set(agentIds));
	if (!read) {
		throw new DureBackendRequestError(
			"agent_spawn_parents_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	}
	return read;
}

/** Exactly one answer per requested Agent at most; anything else is not
 * this read's answer. */
function parseRunParents(
	value: unknown,
	requested: ReadonlySet<string>,
): AgentRunParentsReadV1 | undefined {
	const result = asRecord(value);
	if (
		result?.schemaVersion !== 1 ||
		!Array.isArray(result.runParents) ||
		!Array.isArray(result.unread)
	) {
		return undefined;
	}
	const parents = new Map<string, AgentRunParentV1>();
	for (const entry of result.runParents) {
		const item = asRecord(entry);
		const agentId = item?.agentId;
		const runParent = parseAgentRunParentV1(item?.runParent);
		if (
			!item ||
			!hasOnlyKeys(item, ["agentId", "runParent"]) ||
			typeof agentId !== "string" ||
			!requested.has(agentId) ||
			parents.has(agentId) ||
			!runParent
		) {
			return undefined;
		}
		parents.set(agentId, runParent);
	}
	const unread = new Set<string>();
	for (const agentId of result.unread) {
		if (
			typeof agentId !== "string" ||
			!requested.has(agentId) ||
			parents.has(agentId) ||
			unread.has(agentId)
		) {
			return undefined;
		}
		unread.add(agentId);
	}
	return { parents, unread };
}
