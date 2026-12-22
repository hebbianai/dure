/**
 * The conversation the person last had open (#3089). The app opens on it,
 * with the Work list as a drawer over it, and the list shows its row open.
 * Kept on this phone across launches; a conversation its computer no longer
 * lists opens nothing, and the list stands alone.
 */

/** A conversation by its key (`recentKey`), or an agent's own by its
 * computer and session. */
export type LastConversation =
	| { readonly talk: string }
	| { readonly hubId: string; readonly sessionId: string };

const KEY = "dure.work.lastConversation";

/** The screens a conversation is open on, as far as this reads them. */
type ConversationScreen =
	| { readonly kind: "talk"; readonly talk: { readonly key: string } }
	| {
			readonly kind: "agent-chat" | "terminal";
			readonly source: { readonly kind: "hub" | "ssh"; readonly id: string };
			readonly session: { readonly session_id: string };
	  };

/** The conversation `screen` has open, or none: a terminal reached by this
 * phone's own SSH is not one the list shows. */
export function conversationOf(screen: { readonly kind: string }): LastConversation | undefined {
	const open = screen as ConversationScreen;
	if (open.kind === "talk") return { talk: open.talk.key };
	if ((open.kind === "agent-chat" || open.kind === "terminal") && open.source.kind === "hub")
		return { hubId: open.source.id, sessionId: open.session.session_id };
	return undefined;
}

/** Names the conversation `screen` shows, of a computer or of this phone's
 * own SSH, or none. */
export function shownConversation(screen: { readonly kind: string }): string | undefined {
	const open = screen as ConversationScreen;
	if (open.kind === "talk") return open.talk.key;
	if (open.kind === "agent-chat" || open.kind === "terminal")
		return JSON.stringify([open.source.kind, open.source.id, open.session.session_id]);
	return undefined;
}

/** A Work row as far as it says which conversation it is. */
interface ConversationRow {
	readonly talk?: { readonly key: string };
	readonly view?: {
		readonly row: { readonly sessionId: string; readonly source: { readonly kind: string; readonly hubId?: string } };
	};
}

/** Whether `row` is the conversation `last`: the one it holds, or its agent's session. */
export function holdsConversation(row: ConversationRow, last: LastConversation | undefined): boolean {
	if (!last) return false;
	if ("talk" in last) return row.talk?.key === last.talk;
	const source = row.view?.row.source;
	return source?.kind === "hub" && source.hubId === last.hubId && row.view?.row.sessionId === last.sessionId;
}

export function sameConversation(a: LastConversation | undefined, b: LastConversation | undefined): boolean {
	return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

export function loadLastConversation(
	storage: Pick<Storage, "getItem"> = localStorage,
): LastConversation | undefined {
	try {
		const kept: unknown = JSON.parse(storage.getItem(KEY) ?? "null");
		if (typeof kept !== "object" || kept === null) return undefined;
		const { talk, hubId, sessionId } = kept as Record<string, unknown>;
		if (typeof talk === "string" && talk) return { talk };
		if (typeof hubId === "string" && hubId && typeof sessionId === "string" && sessionId)
			return { hubId, sessionId };
		return undefined;
	} catch {
		return undefined;
	}
}

export function saveLastConversation(
	last: LastConversation | undefined,
	storage: Pick<Storage, "setItem" | "removeItem"> = localStorage,
): void {
	try {
		if (last) storage.setItem(KEY, JSON.stringify(last));
		else storage.removeItem(KEY);
	} catch {
		// A phone that keeps nothing opens on the list.
	}
}
