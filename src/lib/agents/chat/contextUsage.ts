import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import {
	isRecord,
	nonBlankString,
	nonNegativeInteger,
	positiveInteger,
} from "@/lib/payloadGuards";
import { fmtTokens } from "@/lib/usage/usageMeter";
import type { AgentChatSessionView } from "./agentChatSessionView";
import {
	observedProviderCatalog,
	observedSessionInit,
	observedTurnSettings,
} from "./observedRuntimeFacts";

type Chat = Pick<AgentChatSessionView, "draftIdentity" | "page">;

export interface ContextUsage {
	itemId: string;
	model: string | undefined;
	percent: number;
	warning: boolean;
	used: string;
	capacity: string;
}

// A resumed runtime continues the timeline. A different conversation cannot
// inherit a reading, even when the same Chat pane and account host it.
export function contextUsageKey({ draftIdentity, page }: Chat) {
	const { backendProfileId, agentId, interactionSessionId } = draftIdentity;
	const binding = page?.binding;
	return JSON.stringify([
		backendProfileId,
		agentId,
		interactionSessionId,
		binding?.providerId,
		binding?.providerConversationRef,
		binding?.timelineEpoch,
	]);
}

export function contextUsage(
	{ draftIdentity, page }: Chat,
	selection?: AgentLaunchSelectionPresentationV1,
	previous?: ContextUsage,
): ContextUsage | undefined {
	if (!page) return;
	const { binding, rows } = page;
	const { providerId } = binding;
	if (
		binding.interactionSessionId !== draftIdentity.interactionSessionId ||
		binding.agentId !== draftIdentity.agentId ||
		(providerId !== "codex" && providerId !== "claude")
	)
		return;

	let reading = previous;
	let reported: string | undefined;
	for (let index = rows.length - 1; index >= 0; index--) {
		const item = rows[index]?.item;
		if (!item) continue;
		const body = item.body;
		if (
			body.type === "conversation_summary" ||
			body.type === "history_boundary"
		)
			return;
		if (body.type !== "provider_evidence") continue;
		const { kind, value } = body;
		if (kind === "conversation_summary") return;
		if (body.namespace !== `provider.${providerId}`) continue;
		if (kind === "provider_session_initialized" || kind === "turn_settings") {
			if (isRecord(value) && nonBlankString(value.model)) {
				if (reported && reported !== value.model) return;
				reported = value.model;
			}
			continue;
		}
		if (kind !== "context_usage") continue;
		if (!isRecord(value)) return;
		const { usedTokens, capacityTokens, model } = value;
		if (
			!nonNegativeInteger(usedTokens) ||
			!positiveInteger(capacityTokens) ||
			(model !== undefined && !nonBlankString(model))
		)
			return;
		let readingModel = model;
		if (!readingModel) {
			const prior = { rows: rows.slice(0, index) };
			readingModel =
				observedTurnSettings(prior)?.model ??
				observedSessionInit(prior).model ??
				(previous?.itemId === item.itemId ? previous.model : undefined);
		}
		const fraction = usedTokens / capacityTokens;
		reading = {
			itemId: item.itemId,
			model: readingModel,
			percent: Math.min(100, Math.round(fraction * 100)),
			warning: fraction >= 0.8,
			used: fmtTokens(usedTokens),
			capacity: fmtTokens(capacityTokens),
		};
		break;
	}
	if (!reading || (reported && reported !== reading.model)) return;
	const selected = selection?.model;
	if (selected && selected !== reading.model) {
		// An unresolved Claude alias alone says nothing about the running model.
		const resolved =
			selection.catalog.resolvedModel ??
			observedProviderCatalog(page)?.find((entry) => entry.value === selected)
				?.resolvedModel;
		const alias = providerId === "claude" && !selected.startsWith("claude-");
		if (resolved && reading.model && resolved !== reading.model) return;
		if (
			!resolved &&
			!alias &&
			(reading.model || selection.nextTurn?.modelWaiting)
		)
			return;
	}
	return reading;
}
