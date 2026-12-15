import type {
	AgentApprovalChoice,
	AgentApprovalRequest,
	ApprovalAnswerState,
	PendingApproval,
} from "@/lib/agents/approvalRequest";
import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import type { NativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import {
	type NativeAgentRequestPlace,
	nativeAgentPendingRequest,
} from "@/lib/agents/chat/nativeAgentPendingRequest";
import { t } from "@/lib/i18n";

/** The desktop chat's presentation of a native agent's pending approval
 * (`@/lib/agents/approvalRequest`) on the shared pending-request card. */

/** The card's answers, in the shared pending-request vocabulary. */
export type NativeAgentApprovalDecision = "allow" | "allow_always" | "deny";

const DECISION_OF: Record<AgentApprovalChoice, NativeAgentApprovalDecision> = {
	approve: "allow",
	approve_always: "allow_always",
	deny: "deny",
};
const CHOICE_OF: ReadonlyMap<string, AgentApprovalChoice> = new Map(
	Object.entries(DECISION_OF).map(([choice, decision]) => [
		decision,
		choice as AgentApprovalChoice,
	]),
);

/** The choices a card may offer: the provider's, and "Always allow" only
 * beside the rule it saves. */
function offeredChoices(request: AgentApprovalRequest): AgentApprovalChoice[] {
	const offered = request.choices.filter(
		(choice) => choice !== "approve_always",
	);
	return request.alwaysRule && offered.length > 0
		? [...offered, "approve_always"]
		: offered;
}

/** The answers the provider offers, as the card's decisions. */
export function nativeAgentApprovalDecisions(
	request: AgentApprovalRequest,
): NativeAgentApprovalDecision[] {
	return offeredChoices(request).map((choice) => DECISION_OF[choice]);
}

/** The offered choice a card answer names, or nothing for anything else. */
export function nativeAgentApprovalChoice(
	request: AgentApprovalRequest,
	answer: unknown,
): AgentApprovalChoice | undefined {
	const decision =
		answer !== null && typeof answer === "object"
			? (answer as { decision?: unknown }).decision
			: undefined;
	const choice =
		typeof decision === "string" ? CHOICE_OF.get(decision) : undefined;
	return choice && offeredChoices(request).includes(choice)
		? choice
		: undefined;
}

/** The approval as the shared pending-request card renders it: the tool as
 * its title and the command, path or address it acts on as its detail. */
export function nativeAgentApprovalCardRequest(
	approval: PendingApproval,
	place: NativeAgentRequestPlace,
): AgentPendingRequestV1 {
	const { toolName, summary } = approval.request;
	return nativeAgentPendingRequest(place, approval.attentionId, "permission", {
		toolName,
		...(summary ? { input: { summary } } : {}),
		presentation: {
			title: t("agents.nativeChat.approval.title", { tool: toolName }),
			...(summary ? { description: summary } : {}),
		},
	});
}

/** One answer from this chat, kept by the pane for the approval it names. */
export interface NativeAgentApprovalAnswer extends ApprovalAnswerState {
	readonly failure?: NativeAgentInputFailure;
}

const ANSWER_ERROR_COPY: Record<string, string> = {
	agent_runtime_native_answer_changed:
		"agents.nativeChat.approval.error.changed",
	agent_runtime_native_changed: "agents.nativeChat.approval.error.changed",
	agent_runtime_native_answer_unavailable:
		"agents.nativeChat.approval.error.unavailable",
	agent_runtime_native_answer_unsupported:
		"agents.nativeChat.approval.error.unavailable",
	backend_transport_capability_missing:
		"agents.nativeChat.approval.error.unavailable",
	agent_runtime_native_answer_unconfirmed:
		"agents.nativeChat.approval.error.unconfirmed",
	backend_request_deadline_exceeded:
		"agents.nativeChat.approval.error.unconfirmed",
};

/** Why an answer did not land, as one sentence; the card then offers the
 * terminal. The token and when it failed stay as the diagnostic detail. */
export function presentNativeAgentApprovalError({
	code,
	atMs,
}: NativeAgentInputFailure): ActionErrorPresentation {
	return {
		message: t(
			ANSWER_ERROR_COPY[code] ?? "agents.nativeChat.approval.error.failed",
		),
		detail: code,
		atMs,
	};
}
