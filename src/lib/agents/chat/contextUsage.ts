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

/** Read only the current page. In particular a new draft can be on screen
 * before its conversation loads, and an older reading can't cross a summary. */
export function contextUsage(
	{ draftIdentity, page }: Pick<AgentChatSessionView, "draftIdentity" | "page">,
	selection?: AgentLaunchSelectionPresentationV1,
) {
	if (!page || selection?.switching || selection?.nextTurn?.modelWaiting)
		return;
	const { binding, rows } = page;
	const { providerId } = binding;
	if (
		binding.interactionSessionId !== draftIdentity.interactionSessionId ||
		binding.agentId !== draftIdentity.agentId ||
		(providerId !== "codex" && providerId !== "claude")
	)
		return;

	let reported: string | undefined;
	for (let index = rows.length - 1; index >= 0; index--) {
		const body = rows[index]?.item.body;
		if (
			body?.type === "conversation_summary" ||
			body?.type === "history_boundary"
		)
			return;
		if (
			body?.type === "lifecycle" &&
			(body.state === "session_ready" || body.state === "session_exited")
		)
			return;
		if (body?.type !== "provider_evidence") continue;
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
		const selected = selection?.model;
		let readingModel = model;
		if (!readingModel && (reported || selected)) {
			const prior = { rows: rows.slice(0, index) };
			readingModel =
				observedTurnSettings(prior)?.model ??
				observedSessionInit(prior).model ??
				undefined;
		}
		if (reported && reported !== readingModel) return;
		if (
			selected &&
			readingModel &&
			selected !== readingModel &&
			!observedProviderCatalog(page)?.some(
				(entry) =>
					entry.value === selected && entry.resolvedModel === readingModel,
			)
		)
			return;
		const fraction = usedTokens / capacityTokens;
		return {
			percent: Math.min(100, Math.round(fraction * 100)),
			warning: fraction >= 0.8,
			used: fmtTokens(usedTokens),
			capacity: fmtTokens(capacityTokens),
		};
	}
}
