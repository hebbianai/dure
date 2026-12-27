import {
	createDureBackendRequester,
	dureBackendCapabilityMissing,
	type DureBackendInvoke,
} from "@/lib/ipc/dureBackend";
import { asRecord } from "@/lib/payloadGuards";

const operation = "agent_runtime.load.v1";

// Only named agents can have a separate row. Other deliveries stay in messageCount.
type AgentLoadSenderV1 =
	| { readonly kind: "person"; readonly name?: string; readonly count: number }
	| { readonly kind: "agent"; readonly name: string; readonly count: number };

/** Load v1 fixes the rolling window at three hours. Today's counts use the person's midnight. */
export interface AgentLoadV1 {
	/** Absent on older backends and unsupported agents. */
	readonly canHandover?: boolean;
	readonly handover?: Handover;
	readonly line?: "often" | "messages" | "long";
	/** The time threshold also holds, even when "often" takes precedence. */
	readonly long?: boolean;
	/** Omitted compactionCount, messageCount or senders means unknown, never zero. */
	readonly compactionCount?: number;
	readonly messageCount?: number;
	readonly senders?: readonly AgentLoadSenderV1[];
	/** True only for a notice to this agent, excluding notices to its manager. */
	readonly toldAgent?: boolean;
	readonly todayCompactionCount: number;
	readonly todayHeldUpSeconds: number;
	readonly heldUpSeconds: number;
	/** Omitted outside an episode. Compare this opaque key for equality only. */
	readonly episode?: string;
	/** Zero when nothing expires. */
	readonly untilMs: number;
}

function count(value: unknown): value is number {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function validSender(value: unknown) {
	const sender = asRecord(value);
	return (
		sender &&
		typeof sender.kind === "string" &&
		count(sender.count) &&
		sender.count > 0 &&
		(sender.name === undefined || typeof sender.name === "string")
	);
}

/** The request rejects unknown fields. A new request field needs its own capability. */
export async function readAgentLoad(
	profileId: string,
	agentId: string,
	hideEpisode?: string,
	invokeCommand?: DureBackendInvoke,
): Promise<AgentLoadV1 | undefined> {
	const request = loadRequester(profileId, invokeCommand);
	try {
		const { result } = await request(operation, {
			schemaVersion: 1,
			agentId,
			dayStartMs: new Date().setHours(0, 0, 0, 0),
			...(hideEpisode && { hideEpisode }),
		});
		const fact = asRecord(result.load);
		if (
			result.schemaVersion !== 1 ||
			!fact ||
			(fact.episode !== undefined && typeof fact.episode !== "string") ||
			(fact.long !== undefined && typeof fact.long !== "boolean") ||
			(fact.toldAgent !== undefined && typeof fact.toldAgent !== "boolean") ||
			(fact.compactionCount !== undefined && !count(fact.compactionCount)) ||
			(fact.messageCount !== undefined && !count(fact.messageCount)) ||
			(fact.line === "often" && !fact.compactionCount) ||
			(fact.line === "messages" && !fact.messageCount) ||
			(fact.senders !== undefined &&
				(!Array.isArray(fact.senders) || !fact.senders.every(validSender))) ||
			![
				fact.todayCompactionCount,
				fact.todayHeldUpSeconds,
				fact.heldUpSeconds,
				fact.untilMs,
			].every(
				(value) =>
					typeof value === "number" && value >= 0 && Number.isFinite(value),
			)
		)
			return;
		const { line, canHandover, handover: progress, ...load } = fact;
		if (profileId === "local") {
			if (canHandover === true) load.canHandover = true;
			const status = handover(progress);
			if (status) load.handover = status;
		}
		if (line === "often" || line === "messages" || line === "long")
			load.line = line;
		// The difference from messageCount is shown under Others.
		if (Array.isArray(load.senders))
			load.senders = load.senders.filter(
				({ kind, name }) => kind === "person" || (kind === "agent" && name),
			);
		return load as unknown as AgentLoadV1;
	} catch (error) {
		if (!dureBackendCapabilityMissing(error, operation)) throw error;
	}
}

export type Handover = {
	state: "waiting" | "writing" | "failed";
	reason?: string;
};

function handover(value: unknown): Handover | undefined {
	const status = asRecord(value);
	if (!status) return;
	const { state, reason } = status;
	if (state === "waiting" || state === "writing") return { state };
	if (state === "failed" && typeof reason === "string")
		return { state, reason };
}

const invalidResponseCode = "agent_load_response_invalid";
function loadRequester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode,
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_load_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_load_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

export async function reduceAgentContext(
	agentId: string,
	invokeCommand?: DureBackendInvoke,
): Promise<Handover> {
	const { result } = await loadRequester("local", invokeCommand)(
		"agent_runtime.reduce_context.v1",
		{
			schemaVersion: 1,
			agentId,
			action: "handover",
		},
	);
	const status = handover(result);
	if (
		!status ||
		result.schemaVersion !== 1 ||
		result.agentId !== agentId ||
		result.action !== "handover"
	)
		throw new Error(invalidResponseCode);
	return status;
}
