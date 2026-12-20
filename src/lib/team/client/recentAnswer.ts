// The core's answer to `recent` (`crates/dure-app/team`, #2651): the reader's
// conversations, the newest message first.
import { count, each, moment, record, text } from "@/lib/team/client/wireReaders";
import type { ConversationId, OrganizationId, PrincipalId } from "@/lib/team/teamModel";

/** The kinds of conversation this build lists by their newest message. */
export type TeamRecentKind = "dm";

/** Where a page of that list ended. */
export interface TeamRecentAfter {
	atMs: number;
	conversation: ConversationId;
}

/** Someone else in a listed conversation. */
export interface TeamRecentParty {
	principal: PrincipalId;
	kind: "person" | "agent";
	/** The agent's id at its backend. */
	agentId?: string;
	name?: string;
	/** The backend no longer has the agent: it takes no answer. */
	gone?: true;
}

export interface TeamRecentRow {
	conversation: ConversationId;
	kind: TeamRecentKind;
	/** Who is in it besides the reader. */
	with: readonly TeamRecentParty[];
	newest: {
		seq: number;
		atMs: number;
		author: PrincipalId;
		/** Its first words, cut by the host. */
		text: string;
		files: number;
	};
	unread: number;
	/** Questions in it that still wait for the person's answer. */
	asking: number;
	lastReadSeq: number;
}

export interface TeamRecentPage {
	organization: OrganizationId;
	items: readonly TeamRecentRow[];
	next?: TeamRecentAfter;
}

function readParty(value: unknown): TeamRecentParty | undefined {
	const doc = record(value);
	if (!doc || !text(doc.principal)) return undefined;
	if (doc.kind !== "person" && doc.kind !== "agent") return undefined;
	return {
		principal: doc.principal,
		kind: doc.kind,
		...(text(doc.agentId) ? { agentId: doc.agentId } : {}),
		...(text(doc.name) ? { name: doc.name } : {}),
		...(doc.here === false ? { gone: true as const } : {}),
	};
}

/** A row of a kind this build has no words for is left out, with what is
 * unread there. */
function readRecentRow(value: unknown): TeamRecentRow | undefined {
	const doc = record(value);
	const newest = record(doc?.newest);
	if (!doc || doc.kind !== "dm" || !text(doc.conversation)) return undefined;
	if (!newest || !count(newest.seq) || !moment(newest.atMs) || !text(newest.author) || !text(newest.text))
		return undefined;
	return {
		conversation: doc.conversation,
		kind: doc.kind,
		with: each(doc.with, readParty),
		newest: {
			seq: newest.seq,
			atMs: newest.atMs,
			author: newest.author,
			text: newest.text,
			files: count(newest.files) ? newest.files : 0,
		},
		unread: count(doc.unread) ? doc.unread : 0,
		asking: count(doc.asking) ? doc.asking : 0,
		lastReadSeq: count(doc.lastReadSeq) ? doc.lastReadSeq : 0,
	};
}

function readRecentAfter(value: unknown): TeamRecentAfter | undefined {
	const doc = record(value);
	return doc && moment(doc.atMs) && text(doc.conversation)
		? { atMs: doc.atMs, conversation: doc.conversation }
		: undefined;
}

export function readRecentPage(value: unknown): TeamRecentPage | undefined {
	const doc = record(value);
	if (!doc || !text(doc.organizationId)) return undefined;
	const next = readRecentAfter(doc.next);
	return {
		organization: doc.organizationId,
		items: each(doc.items, readRecentRow),
		...(next ? { next } : {}),
	};
}
