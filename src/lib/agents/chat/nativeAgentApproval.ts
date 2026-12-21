import type {
	AgentApprovalChoice,
	AgentApprovalRequest,
	PendingApproval,
} from "@/lib/agents/approvalRequest";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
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
 * its title, the command, path or address it acts on as its detail, and why
 * the agent asks under it. */
export function nativeAgentApprovalCardRequest(
	approval: PendingApproval,
	place: NativeAgentRequestPlace,
): AgentPendingRequestV1 {
	const { toolName, summary, reason } = approval.request;
	return nativeAgentPendingRequest(place, approval.attentionId, "permission", {
		toolName,
		...(summary ? { input: { summary } } : {}),
		presentation: {
			title: t("agents.nativeChat.approval.title", { tool: toolName }),
			...(summary ? { description: summary } : {}),
			...(reason ? { decisionReason: reason } : {}),
		},
	});
}
