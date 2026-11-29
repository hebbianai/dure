export {
	buildPendingQuestionAnswers,
	parsePendingPermissionPresentation,
	parsePendingQuestions,
	presentPendingAnswer,
} from "../../../../cli/lib/contracts/agent-pending-presentation.mjs";

import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";

/** The display state a pending request holds its agent in: a permission is
 * an approval, a question asks for input. The request card draws its mark
 * from the shared status table (agentStatusMark.ts) with it, so the card and
 * the agent's row show the same needs-you mark. */
export const PENDING_REQUEST_DISPLAY_STATE: Readonly<
	Record<AgentPendingRequestV1["request"]["kind"], AgentDisplayState>
> = {
	permission: "blocked",
	question: "input",
};

/** The provider tool whose permission request is a plan-mode exit (Claude). */
const PLAN_APPROVAL_TOOLS = new Set(["ExitPlanMode"]);

export interface PendingPlanApproval {
	readonly plan: string | null;
	readonly planFilePath: string | null;
}

function nonEmptyText(value: unknown): string | null {
	return typeof value === "string" && value.trim() ? value : null;
}

/** A permission request that asks to leave plan mode and start working. The
 * plan text is shown when the provider put it in the request; a newer CLI
 * may only name the file it saved the plan to. */
export function parsePendingPlanApproval(
	payload: unknown,
): PendingPlanApproval | undefined {
	if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
		return undefined;
	}
	const request = payload as Record<string, unknown>;
	if (typeof request.toolName !== "string" || !PLAN_APPROVAL_TOOLS.has(request.toolName)) {
		return undefined;
	}
	const input =
		typeof request.input === "object" && request.input !== null && !Array.isArray(request.input)
			? (request.input as Record<string, unknown>)
			: {};
	return {
		plan: nonEmptyText(input.plan),
		planFilePath: nonEmptyText(input.planFilePath) ?? nonEmptyText(input.filePath),
	};
}
