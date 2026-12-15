import { hasOnlyKeys, asRecord as record } from "@/lib/payloadGuards";
import type {
	AgentNoticePartV1,
	AgentNoticeV1,
	ChildOutcomeV1,
} from "./agentConversationTypes";
import { boundedText, nullableDomainId, token } from "./agentConversationGuards";

const CHILD_OUTCOMES: readonly ChildOutcomeV1[] = [
	"turn_completed",
	"input_required",
	"dialog_open",
	"held_prompts",
	"approval_required",
	"error",
	"exited",
	"session_ended",
	"stopped",
];
const MAX_NOTICE_PARTS = 256;
const MAX_NOTICE_NAME_BYTES = 256;

/** Dure's notice as a v8 backend writes it, or `undefined`. */
export function parseAgentNoticeV1(value: unknown): AgentNoticeV1 | undefined {
	const notice = record(value);
	if (
		!notice ||
		!hasOnlyKeys(notice, ["kind", "parts", "revision"]) ||
		notice.kind !== "child_results" ||
		!token(notice.revision) ||
		!Array.isArray(notice.parts) ||
		notice.parts.length === 0 ||
		notice.parts.length > MAX_NOTICE_PARTS
	)
		return undefined;
	const parts: AgentNoticePartV1[] = [];
	for (const value of notice.parts) {
		const part = record(value);
		if (
			!part ||
			!hasOnlyKeys(part, ["agentId", "name", "outcome"]) ||
			!nullableDomainId(part.agentId) ||
			!token(part.name) ||
			!boundedText(part.name, MAX_NOTICE_NAME_BYTES, false) ||
			!CHILD_OUTCOMES.includes(part.outcome as ChildOutcomeV1)
		)
			return undefined;
		parts.push({
			agentId: part.agentId,
			name: part.name,
			outcome: part.outcome as ChildOutcomeV1,
		});
	}
	return { kind: "child_results", parts, revision: notice.revision };
}
