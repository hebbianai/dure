// Each Agent's read marks as its backend keeps them (#2056): how many turns
// of each of its turn counts the person has read. A write only raises a
// mark, and the backend announces each Agent whose mark rose, so a window
// that did not raise it reads it again.
import type { AgentReadMarks } from "@/lib/agents/agentReadMarks";
import { t } from "@/lib/i18n";
import {
	type DureAgentChangeEventV1,
	subscribeDureAgentChanges,
} from "@/lib/ipc/dureAgentChanges";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type {
	DureBackendFeedOptionsV1,
	DureBackendFeedSubscriptionV1,
} from "@/lib/ipc/dureBackendFeed";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const CAPABILITY = "agent_read.v1";
/** The most Agents one read names; the backend refuses more. */
export const AGENT_READ_BATCH = 128;

/** One Agent's mark in one turn count. */
export interface AgentReadMarkV1 {
	readonly agentId: string;
	readonly terminalEpoch: string;
	readonly readThrough: number;
}

/** The backend predates read marks: it keeps none. */
export function agentReadUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, CAPABILITY);
}

/** The backend keeps no mark of the Agent: it does not know it, removed it,
 * or runs no runtime of it to count its turns by. Asking again fails the
 * same way. */
export function agentReadRefused(error: unknown): boolean {
	return (
		error instanceof DureBackendRequestError &&
		error.failure.kind === "operation" &&
		error.failure.disposition === "terminal"
	);
}

function requester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_read_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_read_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_read_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"agent_read_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** One mark as the backend words it, for one of `requested`; anything else
 * is not one. */
function parseMark(
	value: unknown,
	requested: ReadonlySet<string>,
): AgentReadMarkV1 | undefined {
	const mark = asRecord(value);
	if (
		!mark ||
		!hasOnlyKeys(mark, ["agentId", "terminalEpoch", "readThrough"]) ||
		typeof mark.agentId !== "string" ||
		!requested.has(mark.agentId) ||
		typeof mark.terminalEpoch !== "string" ||
		mark.terminalEpoch === "" ||
		!Number.isSafeInteger(mark.readThrough) ||
		(mark.readThrough as number) < 0
	) {
		return undefined;
	}
	return {
		agentId: mark.agentId,
		terminalEpoch: mark.terminalEpoch,
		readThrough: mark.readThrough as number,
	};
}

/** Every mark of each of these Agents, by Agent id; an Agent with none has
 * an empty record. */
export async function readAgentReadMarks(
	profileId: string,
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<ReadonlyMap<string, AgentReadMarks>> {
	const { result } = await requester(profileId, invokeCommand)(
		"agent_read.marks",
		{ schemaVersion: 1, agentIds: [...agentIds] },
		{ kind: "complete_selected_snapshot" },
	);
	const requested = new Set(agentIds);
	const marks = new Map<string, Record<string, number>>(
		agentIds.map((agentId) => [agentId, {}]),
	);
	if (result.schemaVersion !== 1 || !Array.isArray(result.marks)) {
		throw invalidResponse();
	}
	for (const entry of result.marks) {
		const mark = parseMark(entry, requested);
		const counts = mark && marks.get(mark.agentId);
		if (!mark || !counts || mark.terminalEpoch in counts) throw invalidResponse();
		counts[mark.terminalEpoch] = mark.readThrough;
	}
	return marks;
}

/** Raises one Agent's mark in one turn count. Resolves to the mark as the
 * backend holds it afterwards: higher when another client read further,
 * lower when the Agent has finished fewer turns, to which it is held. */
export async function markAgentRead(
	profileId: string,
	mark: AgentReadMarkV1,
	invokeCommand?: DureBackendInvoke,
): Promise<AgentReadMarkV1> {
	const { result } = await requester(profileId, invokeCommand)("agent_read.mark", {
		schemaVersion: 1,
		agentId: mark.agentId,
		terminalEpoch: mark.terminalEpoch,
		readThrough: mark.readThrough,
	});
	const stored = parseMark(result.mark, new Set([mark.agentId]));
	if (
		result.schemaVersion !== 1 ||
		typeof result.changed !== "boolean" ||
		!stored ||
		stored.terminalEpoch !== mark.terminalEpoch
	) {
		throw invalidResponse();
	}
	return stored;
}

/** The backend subscription that names each Agent whose mark another client
 * raised. */
const AGENT_READ_CHANGES = {
	operation: "agent_read.changes.subscribe",
	capability: CAPABILITY,
	topic: "agent_read.changes",
	subscriptionPrefix: "agent-read-changes",
	invalidResponseCode: "agent_read_changes_response_invalid",
	invalidResponseMessage: "ipc.dureRun.invalidResponse",
	requestFailedCode: "agent_read_changes_transport_failed",
	requestFailedMessage: "ipc.dureRun.requestFailed",
} as const;

/** Subscribe to the read mark changes of one backend profile. Resolves to
 * `null` when that backend predates read marks. */
export function subscribeDureAgentReadChanges(
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(AGENT_READ_CHANGES, profileId, onEvent, options);
}
