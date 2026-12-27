import {
	createDureBackendRequester,
	dureBackendCapabilityMissing,
	type DureBackendInvoke,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";

const operation = "agent_runtime.compaction.v1";

export interface CompactionV1 {
	readonly heldSeconds: number;
	readonly todayCount: number;
	readonly todaySeconds: number;
	readonly showLine: boolean;
	readonly figureSeconds: number;
	readonly episode: string;
	readonly untilMs: number;
}

export async function readCompaction(
	profileId: string,
	agentId: string,
	hideEpisode?: string,
	invokeCommand?: DureBackendInvoke,
): Promise<CompactionV1 | undefined> {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "compaction_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "compaction_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "compaction_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	try {
		const { result } = await request(operation, {
			schemaVersion: 1,
			agentId,
			dayStartMs: new Date().setHours(0, 0, 0, 0),
			...(hideEpisode && { hideEpisode }),
		});
		const fact = asRecord(result.compaction);
		if (
			result.schemaVersion !== 1 ||
			!fact ||
			typeof fact.episode !== "string" ||
			typeof fact.showLine !== "boolean" ||
			![
				fact.heldSeconds,
				fact.todayCount,
				fact.todaySeconds,
				fact.figureSeconds,
				fact.untilMs,
			].every(
				(value) =>
					typeof value === "number" && value >= 0 && Number.isFinite(value),
			)
		)
			return;
		return fact as unknown as CompactionV1;
	} catch (error) {
		if (!dureBackendCapabilityMissing(error, operation)) throw error;
	}
}
