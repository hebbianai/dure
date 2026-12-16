import { hasOnlyKeys, asRecord as record } from "@/lib/payloadGuards";
import type {
	AgentNoticePartV1,
	AgentNoticeSenderV1,
	AgentNoticeV1,
	ChildOutcomeV1,
} from "./agentConversationTypes";
import {
	boundedText,
	nullableDomainId,
	token,
} from "./agentConversationGuards";

/** What can become of a child Run, as the backend names it. The phone reads
 * the same list. */
export const CHILD_OUTCOMES: readonly ChildOutcomeV1[] = [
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
export const MAX_NOTICE_PARTS = 256;
const MAX_NOTICE_NAME_BYTES = 256;

/** The name a child Run was started under, as the app takes it. The phone
 * takes the same. */
export const noticePartName = (value: unknown): value is string =>
	token(value) && boundedText(value, MAX_NOTICE_NAME_BYTES, false);

/** At most this many bytes of a remote sender's label, profile, ID or name,
 * as the backend bounds them. */
const MAX_SENDER_BYTES = 256;

/** A remote sender's label, profile, ID or name as the app takes it: nonempty
 * and bounded. */
const senderText = (value: unknown): value is string =>
	typeof value === "string" && boundedText(value, MAX_SENDER_BYTES, false);

/** Who a remote message is from, or `undefined`. The phone reads its
 * sender with the same bounds. */
export function parseNoticeSender(
	value: unknown,
): AgentNoticeSenderV1 | undefined {
	const sender = record(value);
	if (
		!sender ||
		!hasOnlyKeys(sender, ["label", "remote"]) ||
		!senderText(sender.label)
	)
		return undefined;
	if (sender.remote === undefined) return { label: sender.label };
	const remote = record(sender.remote);
	if (
		!remote ||
		!hasOnlyKeys(remote, ["profileId", "agentId", "name"]) ||
		!senderText(remote.profileId) ||
		!senderText(remote.agentId) ||
		(remote.name !== undefined && !senderText(remote.name))
	)
		return undefined;
	return {
		label: sender.label,
		remote: {
			profileId: remote.profileId,
			agentId: remote.agentId,
			...(remote.name === undefined ? {} : { name: remote.name as string }),
		},
	};
}

/** Dure's notice as a v8 or v9 backend writes it, or `undefined`. */
export function parseAgentNoticeV1(value: unknown): AgentNoticeV1 | undefined {
	const notice = record(value);
	if (notice?.kind === "remote_message") {
		const sender = parseNoticeSender(notice.sender);
		if (
			!sender ||
			!hasOnlyKeys(notice, ["kind", "parts", "revision", "sender"]) ||
			!token(notice.revision) ||
			!Array.isArray(notice.parts) ||
			notice.parts.length !== 0
		)
			return undefined;
		return { kind: "remote_message", sender, revision: notice.revision };
	}
	return parseChildResultsNotice(notice);
}

function parseChildResultsNotice(
	notice: Record<string, unknown> | undefined,
): AgentNoticeV1 | undefined {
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
			!noticePartName(part.name) ||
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
