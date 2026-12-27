// The list of the newest conversations (the core's `recent` read), read at the
// boundary.
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { count, type Document, each, moment, record, text } from "@/lib/team/client/wireReaders";
import type { ConversationId, TeamParty, TeamRecentConversation } from "@/lib/team/teamModel";

/** A place in the list of newest conversations. */
export interface TeamRecentPlace {
	atMs: number;
	conversation: ConversationId;
}

/** A page of the list; `next` while more may follow. */
export interface TeamRecentPage {
	items: readonly TeamRecentConversation[];
	next?: TeamRecentPlace;
}

function failedStart(value: unknown): TeamRecentConversation["failedStart"] {
	// Null means this item's receipt was unreadable. Absence is a good read.
	if (value === null) return null;
	const doc = record(value);
	if (!doc || !moment(doc.startFailedAtMs) || !doc.startFailedAtMs) return undefined;
	const { stage, reason } = doc;
	if (stage === "folder_not_trusted") return { startFailedAtMs: doc.startFailedAtMs, stage };
	return {
		startFailedAtMs: doc.startFailedAtMs,
		// A step this build doesn't know is still a start that failed.
		stage: stage === "worktree" || stage === "runtime_launch" || stage === "structured_launch" || stage === "interrupted" ? stage : "other",
		...(text(reason) && /^[a-z][a-z0-9_]{0,99}$/.test(reason) ? { reason } : {}),
	};
}

function readParty(value: unknown): TeamParty | undefined {
	const doc = record(value);
	if (!doc || !text(doc.principal)) return undefined;
	const provider = PROVIDER_IDS.find((id) => id === doc.provider);
	return {
		principal: doc.principal,
		kind: doc.kind === "person" || doc.kind === "agent" ? doc.kind : "unknown",
		...(text(doc.agentId) ? { agentId: doc.agentId } : {}),
		...(text(doc.name) ? { name: doc.name } : {}),
		...(typeof doc.here === "boolean" ? { here: doc.here } : {}),
		...(provider ? { provider } : {}),
		...(text(doc.project) ? { project: doc.project } : {}),
	};
}

/** A row of the newest conversations; none for a kind this build does not
 * know, which it could not show. */
function readRecent(value: unknown): TeamRecentConversation | undefined {
	const doc = record(value);
	const newest = record(doc?.newest);
	if (!doc || !text(doc.conversation) || (doc.kind !== "channel" && doc.kind !== "dm")) return undefined;
	if (!newest || !count(newest.seq) || !moment(newest.atMs) || !text(newest.author)) return undefined;
	const start = doc.kind === "dm" ? failedStart(doc.failedStart) : undefined;
	return {
		...(start !== undefined ? { failedStart: start } : {}),
		conversation: doc.conversation,
		kind: doc.kind,
		with: each(doc.with, readParty),
		...(doc.messagesWithdrawn === true ? { messagesWithdrawn: true } : {}),
		...(doc.messagesReceived === true ? { messagesReceived: true } : {}),
		...(doc.messagesUnconfirmed === true ? { messagesUnconfirmed: true } : {}),
		newest: {
			seq: newest.seq,
			atMs: newest.atMs,
			author: newest.author,
			text: text(newest.text) ? newest.text : "",
			files: count(newest.files) ? newest.files : 0,
		},
		unread: count(doc.unread) ? doc.unread : 0,
		lastReadSeq: count(doc.lastReadSeq) ? doc.lastReadSeq : 0,
		...(count(doc.asking) ? { asking: doc.asking } : {}),
	};
}

function readRecentPlace(value: unknown): TeamRecentPlace | undefined {
	const doc = record(value);
	return doc && moment(doc.atMs) && text(doc.conversation)
		? { atMs: doc.atMs, conversation: doc.conversation }
		: undefined;
}

export function readRecentPage(body: Document): TeamRecentPage {
	const next = readRecentPlace(body.next);
	return { items: each(body.items, readRecent), ...(next ? { next } : {}) };
}
