import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import { sameObservedTurnModel } from "@/lib/agents/providerModels";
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

type Chat = Pick<
	AgentChatSessionView,
	"draftIdentity" | "page" | "continuousFrom"
>;

export interface ContextUsage {
	lastSequence: number;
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
	if (
		!binding ||
		binding.agentId !== agentId ||
		binding.interactionSessionId !== interactionSessionId
	)
		return null;
	return JSON.stringify([
		backendProfileId,
		agentId,
		interactionSessionId,
		binding.providerId,
		binding.providerConversationRef,
		binding.timelineEpoch,
	]);
}

// After a reconnect a fresh tail may skip a summary or a change of model.
// Advance the cursor on every continuous page, even without a new report.
function carry<T extends { lastSequence: number }>(
	{ page, continuousFrom }: Chat,
	previous?: T,
) {
	if (!page) return;
	const first = continuousFrom ?? page.rows[0]?.cursor.sequence;
	const lastSequence = page.finalCursor.sequence;
	if (
		previous &&
		first !== undefined &&
		first <= previous.lastSequence + 1 &&
		lastSequence >= previous.lastSequence
	)
		return { ...previous, lastSequence };
}

/** The pinned Chat can resolve aliases differently from the installed CLI.
 * Its catalog may leave the page before the first usage report arrives. */
export function contextCatalog(
	session: Chat,
	previous?: ContextCatalog,
): ContextCatalog | undefined {
	const { page } = session;
	if (!page) return;
	const models = observedProviderCatalog(
		page,
		`provider.${page.binding.providerId}`,
	);
	return models
		? { models, lastSequence: page.finalCursor.sequence }
		: carry(session, previous);
}

export interface ContextCatalog {
	lastSequence: number;
	models: NonNullable<ReturnType<typeof observedProviderCatalog>>;
}

export function contextUsage(
	session: Chat,
	selection?: AgentLaunchSelectionPresentationV1,
	previous?: ContextUsage,
	catalog?: ContextCatalog,
): ContextUsage | undefined {
	const { draftIdentity, page } = session;
	if (!page) return;
	const { binding, rows } = page;
	const { providerId } = binding;
	if (
		binding.interactionSessionId !== draftIdentity.interactionSessionId ||
		binding.agentId !== draftIdentity.agentId ||
		(providerId !== "codex" && providerId !== "claude")
	)
		return;

	const models = (catalog ?? contextCatalog(session))?.models;
	let reading = carry(session, previous);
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
		if (
			kind === "provider_session_initialized" ||
			kind === "turn_settings" ||
			kind === "session_turn_settings"
		) {
			if (isRecord(value) && nonBlankString(value.model)) {
				if (
					reported &&
					!sameObservedTurnModel(providerId, reported, value.model, models)
				)
					return;
				reported ??= value.model;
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
				(reading?.itemId === item.itemId ? reading.model : undefined);
		}
		const fraction = usedTokens / capacityTokens;
		reading = {
			lastSequence: page.finalCursor.sequence,
			itemId: item.itemId,
			model: readingModel,
			percent: Math.min(100, Math.round(fraction * 100)),
			warning: fraction >= 0.8,
			used: fmtTokens(usedTokens),
			capacity: fmtTokens(capacityTokens),
		};
		break;
	}
	if (
		!reading ||
		(reported &&
			(!reading.model ||
				!sameObservedTurnModel(providerId, reported, reading.model, models)))
	)
		return;
	const selected = selection?.model;
	if (selected && selected !== reading.model) {
		// An unresolved Claude alias alone says nothing about the running model.
		const resolved = (catalog ?? contextCatalog(session))?.models.find(
			(entry) => entry.value === selected,
		)?.resolvedModel;
		const alias = providerId === "claude" && !selected.startsWith("claude-");
		if (
			resolved &&
			reading.model &&
			!sameObservedTurnModel(providerId, resolved, reading.model, models)
		)
			return;
		if (
			!resolved &&
			!alias &&
			(reading.model || selection.nextTurn?.modelWaiting)
		)
			return;
	}
	return reading;
}
