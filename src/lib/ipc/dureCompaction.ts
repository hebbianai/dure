import {
	createDureBackendRequester,
	dureBackendCapabilityMissing,
	type DureBackendInvoke,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";

const operation = "agent_runtime.compaction.v1";

interface Sender {
	readonly name?: string;
	readonly count: number;
}

export interface CompactionV1 {
	readonly line?: "often" | "messages" | "long";
	readonly long?: boolean;
	readonly compactionCount?: number;
	readonly messageCount?: number;
	readonly toldAgent?: boolean;
	readonly senders?: readonly Sender[];
	readonly heldSeconds: number;
	readonly todayCount: number;
	readonly todaySeconds: number;
	readonly showLine: boolean;
	readonly figureSeconds: number;
	readonly episode: string;
	readonly untilMs: number;
}

function count(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function validSender(value: unknown) {
	const sender = asRecord(value);
	return (
		sender &&
		count(sender.count) &&
		sender.count > 0 &&
		(sender.name === undefined || typeof sender.name === "string")
	);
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
			(fact.line !== undefined &&
				fact.line !== "often" &&
				fact.line !== "messages" &&
				fact.line !== "long") ||
			(fact.long !== undefined && typeof fact.long !== "boolean") ||
			(fact.toldAgent !== undefined && typeof fact.toldAgent !== "boolean") ||
			(fact.compactionCount !== undefined && !count(fact.compactionCount)) ||
			(fact.messageCount !== undefined && !count(fact.messageCount)) ||
			(fact.line === "often" && !fact.compactionCount) ||
			(fact.line === "messages" && !fact.messageCount) ||
			(fact.senders !== undefined &&
				(!Array.isArray(fact.senders) || !fact.senders.every(validSender))) ||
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
