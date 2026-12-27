export {
	buildPendingQuestionAnswers,
	parsePendingPermissionPresentation,
	parsePendingQuestions,
	parsePendingReconnect,
	presentPendingAnswer,
} from "../../../../cli/lib/contracts/agent-pending-presentation.mjs";

export type {
	PendingPermissionFiles,
	PendingReconnectPresentation,
} from "../../../../cli/lib/contracts/agent-pending-presentation.mjs";

import {
	isPendingPlanApproval,
	parsePendingPermissionPresentation,
	parsePendingQuestions,
	parsePendingReconnect,
} from "../../../../cli/lib/contracts/agent-pending-presentation.mjs";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";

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

/** Whether a permission request's payload says more than its card: anything
 * but the tool the `title` names and the texts the card shows whole. */
export function permissionSaysMore(
	payload: unknown,
	title: string | null | undefined,
	texts: readonly (string | null | undefined)[],
): boolean {
	if (typeof payload !== "object" || payload === null) return true;
	return Object.entries(payload).some(([field, value]) => {
		if (field === "presentation") return false;
		if (field === "toolName" && typeof value === "string") {
			return !title?.includes(value);
		}
		return saysMore(value, texts);
	});
}

/** The fields of a question and of its options that a question card shows
 * (`parsePendingQuestions`). */
const SHOWN_QUESTION_FIELDS = [
	"id",
	"question",
	"header",
	"options",
	"multiSelect",
	"allowOther",
	"isSecret",
];
const SHOWN_OPTION_FIELDS = ["label", "description"];

/** Whether a question request's payload says more than its card: anything
 * but the questions and options the card shows, or a shape it cannot read. */
export function questionSaysMore(payload: unknown): boolean {
	if (parsePendingQuestions(payload) === undefined) return true;
	const only = (value: unknown, fields: readonly string[]) =>
		Object.keys(value as object).every((field) => fields.includes(field));
	// The parse read every question as an object with its options.
	const { input } = payload as {
		input: { questions: { options: object[] }[] };
	};
	return !(
		only(payload, ["input"]) &&
		only(input, ["questions"]) &&
		input.questions.every(
			(question) =>
				only(question, SHOWN_QUESTION_FIELDS) &&
				question.options.every((option) => only(option, SHOWN_OPTION_FIELDS)),
		)
	);
}

function saysMore(
	value: unknown,
	texts: readonly (string | null | undefined)[],
): boolean {
	if (value === null || value === undefined) return false;
	if (typeof value !== "object") return !texts.includes(String(value));
	return Object.values(value).some((item) => saysMore(item, texts));
}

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
	if (!isPendingPlanApproval(payload)) return undefined;
	const request = payload as Record<string, unknown>;
	const input =
		typeof request.input === "object" && request.input !== null && !Array.isArray(request.input)
			? (request.input as Record<string, unknown>)
			: {};
	return {
		plan: nonEmptyText(input.plan),
		planFilePath: nonEmptyText(input.planFilePath) ?? nonEmptyText(input.filePath),
	};
}

/** What a waiting request is called in one line: the heading of its card.
 * A plan to review, a permission by the title its provider gave it, the
 * connector to reconnect, or that the agent needs an answer. */
export function pendingRequestHeading(
	request: Pick<AgentPendingRequestV1["request"], "kind" | "payload">,
): string {
	if (request.kind === "permission") {
		return parsePendingPlanApproval(request.payload)
			? t("agents.chat.planApprovalTitle")
			: (parsePendingPermissionPresentation(request.payload).title ??
					t("agents.chat.permissionRequired"));
	}
	const reconnect = parsePendingReconnect(request.payload);
	return reconnect
		? t("agents.chat.reconnect.title", { connector: reconnect.connector })
		: t("agents.chat.questionRequired");
}

/** What a waiting request is called where no card shows it (the quick
 * message box, #3098): its card's heading, which says what is waiting in
 * every case but one. A permission's heading is only the title its provider
 * gave it ("Bash"), which the card's buttons explain; alone on a line it
 * follows the words that a permission is required. */
export function pendingRequestLine(
	request: Pick<AgentPendingRequestV1["request"], "kind" | "payload">,
): string {
	const heading = pendingRequestHeading(request);
	if (request.kind !== "permission" || parsePendingPlanApproval(request.payload)) return heading;
	const required = t("agents.chat.permissionRequired");
	return heading === required ? heading : `${required} · ${heading}`;
}
