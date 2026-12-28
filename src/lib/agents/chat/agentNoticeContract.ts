import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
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
import { parseTurnFailureReason } from "./turnFailureReason";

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

/** Dure's notice as a v8, v9 or v10 backend writes it, or `undefined`. From
 * v10 each carries its summary, one English sentence that stands alone: a
 * kind this app doesn't know, or can't read, is drawn as that sentence,
 * never refused with the page it is in (#2790). */
export function parseAgentNoticeV1(value: unknown): AgentNoticeV1 | undefined {
	const notice = record(value);
	if (!notice) return undefined;
	const { summary, ...rest } = notice;
	const known = parseKnownNotice(rest);
	// A summary is one line of at most 512 bytes, as the backend bounds it.
	if (known || !token(summary)) return known;
	return {
		kind: "other",
		summary,
		revision: token(notice.revision) ? notice.revision : "unknown",
	};
}

function parseKnownNotice(
	notice: Record<string, unknown>,
): AgentNoticeV1 | undefined {
	if (notice.kind === "remote_message") {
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
	if (notice.kind === "account_move") {
		// A provider this app doesn't know reads by the summary, which names it.
		const provider = PROVIDER_IDS.find((id) => id === notice.provider);
		const fromProvider = PROVIDER_IDS.find((id) => id === notice.fromProvider);
		if (
			!hasOnlyKeys(notice, [
				"kind",
				"parts",
				"revision",
				"stoppedBy",
				"provider",
				"fromProvider",
			]) ||
			(notice.provider !== undefined && !provider) ||
			!token(notice.revision) ||
			!Array.isArray(notice.parts) ||
			notice.parts.length !== 0
		)
			return undefined;
		const stoppedBy = parseTurnFailureReason(
			typeof notice.stoppedBy === "string" ? notice.stoppedBy : undefined,
		);
		return {
			kind: "account_move",
			revision: notice.revision,
			...(stoppedBy ? { stoppedBy } : {}),
			...(provider ? { provider } : {}),
			...(fromProvider ? { fromProvider } : {}),
		};
	}
	if (notice.kind === "lost_answer" || notice.kind === "cut_turn") {
		const { kind, revision } = notice;
		return hasOnlyKeys(notice, ["kind", "parts", "revision"]) && token(revision)
			? { kind, revision }
			: undefined;
	}
	return parseChildResultsNotice(notice);
}

function parseChildResultsNotice(
	notice: Record<string, unknown>,
): AgentNoticeV1 | undefined {
	if (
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
