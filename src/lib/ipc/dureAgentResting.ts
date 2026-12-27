import type { RestingAfterFailure } from "@/lib/agents/agentStateModel";
import {
	parseTurnFailureReason,
	stoppedAtLimit,
} from "@/lib/agents/chat/turnFailureReason";
import { asRecord, nonNegativeInteger } from "@/lib/payloadGuards";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "./dureBackend";

function predatesRestingList(error: unknown): boolean {
	return (
		dureBackendCapabilityMissing(error, "agent_runtime.resting.list.v1") ||
		(error instanceof DureBackendRequestError && error.code === "backend_operation_unsupported")
	);
}

/** Who rests on a backend (#3928), by Agent id. */
export interface RestingAgents {
	/** Since when, in Unix ms. */
	readonly since: Readonly<Record<string, number>>;
	/** Those whose last turn failed: resting doesn't settle that. `"limit"`
	 * when the backend recorded a usage/rate limit reason, `true` otherwise. */
	readonly afterFailure: Readonly<Record<string, RestingAfterFailure>>;
}

/** Since when each Agent of this backend rests: stopped while it was
 * idle, with its conversation kept, until a message or a person wakes it
 * (#3928). Undefined from a backend that predates the list, where nothing
 * rests. An entry this app can't read is left out: its Agent reads as ended.
 * So does one that a schedule started: each of its Runs starts another Agent,
 * and those asleep would fill Work (#3595). */
export async function readRestingAgents(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<RestingAgents | undefined> {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_resting_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_resting_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_resting_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const answer = await request(
		"agent_runtime.resting.list",
		{ schemaVersion: 1 },
		{ kind: "complete_selected_snapshot" },
	).catch((error: unknown) => {
		if (predatesRestingList(error)) return undefined;
		throw error;
	});
	if (!answer) return undefined;
	const { result } = answer;
	const since: Record<string, number> = {};
	const afterFailure: Record<string, RestingAfterFailure> = {};
	for (const raw of Array.isArray(result.agents) ? result.agents : []) {
		const entry = asRecord(raw);
		if (typeof entry?.agentId === "string" && nonNegativeInteger(entry.restingSinceMs) && entry.startedBySchedule !== true) {
			since[entry.agentId] = entry.restingSinceMs;
			const failed = asRecord(entry.lastTurnFailed);
			if (failed) {
				const reason = parseTurnFailureReason(
					typeof failed.reason === "string" ? failed.reason : undefined,
				);
				afterFailure[entry.agentId] = stoppedAtLimit(reason) ? "limit" : true;
			}
		}
	}
	return { since, afterFailure };
}
