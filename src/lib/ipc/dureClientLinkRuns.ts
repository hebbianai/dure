// The Runs this computer recorded starting on remote backends (#1799), as its
// own backend reads them back (`client_link.runs`): which agent of this
// computer started each child agent there, and over which profile. The Work
// view draws a remote Run under that agent from this record, never from what
// the remote says.

import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const OPERATION = "client_link.runs";
const CAPABILITY = "client_link.v1";

/** One recorded Run: the agent of this computer that started `childAgentId`
 * on the backend `profileId` reaches. */
export interface RecordedRunV1 {
	readonly profileId: string;
	readonly childAgentId: string;
	readonly parentAgentId: string;
}

/** This computer's backend predates the read, or keeps no client links: it
 * records no Runs to read, now or later this app session. */
export function clientLinkRunsUnsupported(error: unknown): boolean {
	return (
		dureBackendCapabilityMissing(error, CAPABILITY) ||
		(error instanceof DureBackendRequestError &&
			error.code === "backend_operation_unsupported")
	);
}

/** The recorded Runs whose child is one of `agentIds`: at most 128, as the
 * backend bounds a read, which the manager link batches keep to. */
export async function readRecordedRuns(
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<readonly RecordedRunV1[]> {
	const request = createDureBackendRequester({
		profileId: "local",
		invokeCommand,
		invalidResponseCode: "client_link_runs_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "client_link_runs_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "client_link_runs_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const response = await request(
		OPERATION,
		{ schemaVersion: 1, agentIds: [...agentIds] },
		{ kind: "complete_selected_snapshot" },
	);
	const runs = parseRecordedRuns(response.result, new Set(agentIds));
	if (!runs) {
		throw new DureBackendRequestError(
			"client_link_runs_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	}
	return runs;
}

/** Each Run as recorded, only for a child that was asked about; anything
 * else is not this read's answer. */
function parseRecordedRuns(
	value: unknown,
	requested: ReadonlySet<string>,
): RecordedRunV1[] | undefined {
	const result = asRecord(value);
	if (result?.schemaVersion !== 1 || !Array.isArray(result.runs)) {
		return undefined;
	}
	const runs: RecordedRunV1[] = [];
	for (const entry of result.runs) {
		const run = asRecord(entry);
		if (
			!run ||
			!hasOnlyKeys(run, ["profileId", "childAgentId", "parentAgentId"]) ||
			typeof run.profileId !== "string" ||
			typeof run.childAgentId !== "string" ||
			typeof run.parentAgentId !== "string" ||
			!requested.has(run.childAgentId)
		) {
			return undefined;
		}
		runs.push({
			profileId: run.profileId,
			childAgentId: run.childAgentId,
			parentAgentId: run.parentAgentId,
		});
	}
	return runs;
}
