import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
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
	readonly handOff?: { agentId: string; name: string; work: string; workers?: number };
	/** Absent on older backends and unsupported agents. */
	readonly canHandover?: boolean;
	readonly handover?: Handover;
	/** The messages kept behind a handover. Absent when none are, and on older backends. */
	readonly messages?: KeptMessages;
	readonly digest?: { count: number; dueAtMs: number };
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
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_load_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_load_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_load_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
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
		const { line, canHandover, handover: progress, messages, handOff, digest, ...load } = fact;
		const held = asRecord(digest);
		if (held && count(held.count) && held.count > 0 && count(held.dueAtMs) && held.dueAtMs > 0)
			load.digest = { count: held.count, dueAtMs: held.dueAtMs };
		const handed = asRecord(handOff);
		if (
			handed &&
			isDureDomainIdV1(handed.agentId) &&
			typeof handed.name === "string" &&
			handed.name.trim() &&
			typeof handed.work === "string" &&
			handed.work.trim() &&
			!/[\r\n]/.test(handed.name + handed.work)
		) {
			const workers = handed.workers;
			load.handOff = {
				agentId: handed.agentId, name: handed.name, work: handed.work,
				...(typeof workers === "number" && Number.isInteger(workers) && workers > 0 && workers <= 32 ? { workers } : {}),
			};
		}
		if (profileId === "local") {
			if (canHandover === true) load.canHandover = true;
			const status = handover(progress);
			if (status) load.handover = status;
		}
		const kept = keptMessages(messages);
		if (kept) load.messages = kept;
		if (line === "often" || line === "messages" || line === "long")
			load.line = line;
		// The total also includes deliveries without a known sender.
		if (Array.isArray(load.senders))
			load.senders = load.senders.filter(
				({ kind, name }) => kind === "person" || (kind === "agent" && name),
			);
		return load as unknown as AgentLoadV1;
	} catch (error) {
		if (!dureBackendCapabilityMissing(error, operation)) throw error;
	}
}

export interface KeptMessages {
	readonly waiting?: number;
	/** The first of those that only the person may send again, and how many there are. */
	readonly unconfirmed?: {
		readonly count: number;
		readonly episode: string;
		readonly state: "uncertain" | "other_conversation";
		readonly text: string;
	};
}

function keptMessages(value: unknown): KeptMessages | undefined {
	const messages = asRecord(value);
	const first = asRecord(messages?.unconfirmed);
	const waiting = messages?.waiting;
	const kept: KeptMessages = {
		...(count(waiting) && waiting > 0 && { waiting }),
		...(first &&
			count(first.count) &&
			first.count > 0 &&
			typeof first.episode === "string" &&
			typeof first.text === "string" && {
				unconfirmed: {
					count: first.count,
					episode: first.episode,
					state:
						first.state === "other_conversation" ? first.state : "uncertain",
					text: first.text,
				},
			}),
	};
	return kept.waiting || kept.unconfirmed ? kept : undefined;
}

export type Handover = {
	state: "waiting" | "writing" | "starting" | "failed" | "uncertain";
	episode?: string;
	reason?: string;
};

export function handover(value: unknown): Handover | undefined {
	const status = asRecord(value);
	if (!status) return;
	const { state, reason } = status;
	const episode =
		typeof status.episode === "string" ? { episode: status.episode } : {};
	if (
		state === "waiting" ||
		state === "writing" ||
		state === "starting" ||
		state === "uncertain"
	)
		return { state, ...episode };
	if (state === "failed" && typeof reason === "string")
		return { state, reason, ...episode };
}
