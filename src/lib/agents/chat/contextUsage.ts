import type { AgentChatDraftIdentity } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type {
	AgentInteractionBindingV1,
	AgentTimelineRowV1,
	AgentTimelineSettledPageV1,
} from "@/lib/agents/chat/agentConversationContract";

export const CONTEXT_USAGE_EVIDENCE_KIND = "context_usage";

type ObservedContextUsageTone = "normal" | "high" | "danger";

interface AvailableContextUsage {
	readonly status: "available";
	readonly usedTokens: number;
	readonly capacityTokens: number;
	readonly remainingTokens: number;
	readonly usedPercent: number;
	readonly remainingPercent: number;
	readonly overCapacity: boolean;
	readonly tone: ObservedContextUsageTone;
	readonly model: string | null;
	readonly observedAtMs: number;
}

interface StaleContextUsage {
	readonly status: "stale";
	readonly reason: "summarized" | "model_changed";
}

type ObservedContextUsage = AvailableContextUsage | StaleContextUsage;

interface RawContextUsageReading {
	readonly usedTokens: number;
	readonly capacityTokens: number;
	readonly model: string | null;
	readonly observedAtMs: number;
}

const HIGH_CONTEXT_PERCENT = 80;
const DANGER_CONTEXT_PERCENT = 95;

function nonNegativeSafeInteger(value: unknown): number | null {
	return typeof value === "number" && Number.isSafeInteger(value) && value >= 0
		? value
		: null;
}

function positiveSafeInteger(value: unknown): number | null {
	return typeof value === "number" && Number.isSafeInteger(value) && value > 0
		? value
		: null;
}

function nonEmptyString(value: unknown): string | null {
	if (typeof value !== "string") return null;
	const trimmed = value.trim();
	return trimmed.length > 0 ? trimmed : null;
}

function parseContextUsageRow(
	row: AgentTimelineRowV1,
): RawContextUsageReading | null {
	const body = row.item.body;
	if (
		body.type !== "provider_evidence" ||
		body.kind !== CONTEXT_USAGE_EVIDENCE_KIND ||
		typeof body.value !== "object" ||
		body.value === null
	) {
		return null;
	}
	const value = body.value as Record<string, unknown>;
	const usedTokens = nonNegativeSafeInteger(value.usedTokens);
	const capacityTokens = positiveSafeInteger(value.capacityTokens);
	if (usedTokens === null || capacityTokens === null) return null;
	return {
		usedTokens,
		capacityTokens,
		model: nonEmptyString(value.model),
		observedAtMs: row.item.createdAtMs,
	};
}

function rowModelFact(
	row: AgentTimelineRowV1,
): { kind: "init" | "started" | "ran"; model: string } | null {
	const body = row.item.body;
	if (
		body.type !== "provider_evidence" ||
		typeof body.value !== "object" ||
		body.value === null
	) {
		return null;
	}
	const value = body.value as Record<string, unknown>;
	const model = nonEmptyString(value.model);
	if (!model) return null;
	if (body.kind === "provider_session_initialized") {
		return { kind: "init", model };
	}
	if (body.kind === "turn_settings") {
		if (value.phase === "started") return { kind: "started", model };
		if (value.phase === "ran") return { kind: "ran", model };
	}
	return null;
}

function priorModel(
	rows: readonly AgentTimelineRowV1[],
	beforeIndex: number,
): string | null {
	for (let index = beforeIndex - 1; index >= 0; index -= 1) {
		const row = rows[index];
		if (!row) continue;
		const fact = rowModelFact(row);
		if (fact) return fact.model;
	}
	return null;
}

function computeUsedPercent(usedTokens: number, capacityTokens: number): number {
	if (usedTokens <= 0) return 0;
	if (usedTokens >= capacityTokens) return 100;
	const rounded = Math.round((usedTokens / capacityTokens) * 100);
	// Avoid showing 100% while tokens still remain inside the window.
	return Math.min(99, rounded);
}

function contextUsageTone(
	usedPercent: number,
	overCapacity: boolean,
): ObservedContextUsageTone {
	if (overCapacity || usedPercent >= DANGER_CONTEXT_PERCENT) return "danger";
	if (usedPercent >= HIGH_CONTEXT_PERCENT) return "high";
	return "normal";
}

/** Authoritative context-window usage for the current conversation, read only
 * from runtime-emitted `context_usage` evidence on the matching session page.
 * Never infers remaining space from transcript length, account limits or
 * another conversation. */
export function observedContextUsage({
	page,
	draftIdentity,
}: {
	page?: {
		readonly binding: Pick<
			AgentInteractionBindingV1,
			"agentId" | "interactionSessionId"
		>;
		readonly rows: AgentTimelineSettledPageV1["rows"];
	};
	draftIdentity: Pick<AgentChatDraftIdentity, "agentId" | "interactionSessionId">;
}): ObservedContextUsage | null {
	const binding = page?.binding;
	if (
		!binding ||
		binding.agentId !== draftIdentity.agentId ||
		binding.interactionSessionId !== draftIdentity.interactionSessionId
	) {
		return null;
	}
	const rows = page.rows;
	let summarizedAfter = false;
	let newerSessionModel: string | null = null;
	let newerStartedModel: string | null = null;
	let newerRanModel: string | null = null;
	let reading: RawContextUsageReading | null = null;
	let readingIndex = -1;

	for (let index = rows.length - 1; index >= 0; index -= 1) {
		const row = rows[index];
		if (!row) continue;
		const parsed = parseContextUsageRow(row);
		if (parsed) {
			reading = parsed;
			readingIndex = index;
			break;
		}
		if (
			row.item.body.type === "conversation_summary" ||
			(row.item.body.type === "provider_evidence" &&
				row.item.body.kind === "conversation_summary")
		) {
			summarizedAfter = true;
			continue;
		}
		const fact = rowModelFact(row);
		if (!fact) continue;
		if (fact.kind === "init" && newerSessionModel === null) {
			newerSessionModel = fact.model;
		} else if (fact.kind === "started" && newerStartedModel === null) {
			newerStartedModel = fact.model;
		} else if (fact.kind === "ran" && newerRanModel === null) {
			newerRanModel = fact.model;
		}
	}

	if (!reading) return null;
	if (summarizedAfter) return { status: "stale", reason: "summarized" };

	const readingModel = reading.model ?? priorModel(rows, readingIndex);
	if (
		newerStartedModel !== null &&
		(readingModel === null || newerStartedModel !== readingModel)
	) {
		return { status: "stale", reason: "model_changed" };
	}
	if (
		newerSessionModel !== null &&
		readingModel !== null &&
		newerSessionModel !== readingModel
	) {
		return { status: "stale", reason: "model_changed" };
	}
	if (
		newerRanModel !== null &&
		readingModel !== null &&
		newerRanModel !== readingModel
	) {
		return { status: "stale", reason: "model_changed" };
	}

	const remainingTokens = Math.max(0, reading.capacityTokens - reading.usedTokens);
	const overCapacity = reading.usedTokens > reading.capacityTokens;
	const usedPercent = computeUsedPercent(
		reading.usedTokens,
		reading.capacityTokens,
	);
	return {
		status: "available",
		usedTokens: reading.usedTokens,
		capacityTokens: reading.capacityTokens,
		remainingTokens,
		usedPercent,
		remainingPercent: 100 - usedPercent,
		overCapacity,
		tone: contextUsageTone(usedPercent, overCapacity),
		model: readingModel,
		observedAtMs: reading.observedAtMs,
	};
}

function trimDecimal(value: number): string {
	return value.toFixed(1).replace(/\.0$/, "");
}

/** Compact token count for context-window labels (`950`, `1.5k`, `84k`, `1M`). */
export function formatContextTokens(tokens: number): string {
	if (!Number.isFinite(tokens) || tokens <= 0) return "0";
	if (tokens < 1_000) return String(Math.round(tokens));
	if (tokens < 10_000) return `${trimDecimal(tokens / 1_000)}k`;
	if (tokens < 999_500) return `${Math.round(tokens / 1_000)}k`;
	return `${trimDecimal(tokens / 1_000_000)}M`;
}

/** Human-readable name of the conversation a context reading belongs to. */
export function formatConversationContextLabel(
	agentName: string | undefined,
	conversationTitle: string | null | undefined,
): string | null {
	const name = nonEmptyString(agentName);
	const title = nonEmptyString(conversationTitle);
	if (name && title) {
		return name.toLowerCase() === title.toLowerCase()
			? name
			: `${name} · ${title}`;
	}
	return name ?? title;
}
