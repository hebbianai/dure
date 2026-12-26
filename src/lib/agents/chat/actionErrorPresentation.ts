import type { CloudInputRefusal } from "./agentChatConnectionError";
import type { AgentTimelineSettledPageV1 } from "./agentConversationContract";
import { turnErrorDetail } from "./turnFailureReason";
import { resolveText, t } from "@/lib/i18n";

/** Backend failure tokens the composer banner can explain in words. The raw
 * token stays attached as the diagnostic detail — humanizing must never cost
 * the one fact an operator needs (the 2026-08-27 outage was prolonged by a
 * masked reason). An unrecognized token renders verbatim. */
const KNOWN_ACTION_ERRORS: Record<string, string> = {
	agent_chat_queue_edit_backend_changed:
		"agents.chat.error.queuedEditBackendChanged",
	agent_chat_queue_edit_input_unavailable:
		"agents.chat.error.queuedEditInputUnavailable",
	agent_conversation_provider_failed: "agents.chat.error.providerFailed",
	agent_conversation_runtime_unavailable:
		"agents.chat.error.runtimeUnavailable",
	agent_conversation_conflict: "agents.chat.error.conflict",
	agent_conversation_not_found: "agents.chat.error.notFound",
	agent_conversation_request_invalid: "agents.chat.error.requestInvalid",
	agent_conversation_store_failed: "agents.chat.error.storeFailed",
	backend_request_deadline_exceeded: "agents.chat.error.deadline",
};

export interface ActionErrorPresentation {
	/** Human sentence when the token is catalogued; the token itself otherwise. */
	readonly message: string;
	/** The raw backend token, kept when it is not already the message. */
	readonly detail?: string;
	/** What the system said, in its own words, without its code: a quieter
	 * line under the sentence. */
	readonly cause?: string;
	/** When the action failed, where that is known. */
	readonly atMs?: number;
	/** The same refusal can reach the transcript before or after the receipt. */
	readonly cloudRow?: CloudInputRefusal;
}

export function shownInTranscript(
	{ cloudRow }: ActionErrorPresentation,
	rows: AgentTimelineSettledPageV1["rows"] | undefined,
): boolean {
	return !!cloudRow?.clientMessageId && !!rows?.some(({ item }) =>
		item.clientMessageId === cloudRow.clientMessageId &&
		item.body.type === "error" && item.body.code === cloudRow.code,
	);
}

export function presentActionError(raw: string | CloudInputRefusal): ActionErrorPresentation {
	if (typeof raw !== "string")
		return { message: resolveText(turnErrorDetail(raw)), cloudRow: raw };
	const key = KNOWN_ACTION_ERRORS[raw];
	if (!key) return { message: raw };
	return { message: t(key), detail: raw };
}

/** A backend refusal in its own words when it carries them (a provider's
 * message, kept verbatim), otherwise the catalogued sentence for its code.
 * The code stays as the detail either way. */
export function presentBackendRefusal(refusal: {
	readonly code: string;
	readonly message: string;
}): ActionErrorPresentation {
	if (!refusal.message || refusal.message === refusal.code)
		return presentActionError(refusal.code);
	return { message: refusal.message, detail: refusal.code };
}
