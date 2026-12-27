import type { FirstStartHint } from "./firstStartHistory";
import type { TeamMessagePage } from "@/lib/team/client/contract";
import type { DirectConversation } from "@/lib/team/direct/directConversations";

export interface FirstConversationFacts {
	answered: boolean;
	/** Unknown when an incomplete read cannot rule out an earlier reply. */
	replied?: boolean;
}

/** The initial note alone never completes Reply. Read the existing transcript. */
export function firstConversationFacts(
	row: DirectConversation,
	page: TeamMessagePage,
	person: string,
	previous?: FirstConversationFacts,
): FirstConversationFacts {
	const agents = new Set(
		row.with
			.filter((party) => party.kind === "agent")
			.map((party) => party.principal),
	);
	let answered = previous?.answered ?? false;
	let replied = previous?.replied ?? false;
	for (const message of page.messages) {
		if (message.deletedAtMs !== undefined || message.notDelivered?.length)
			continue;
		if (agents.has(message.author)) answered = true;
		if (
			answered &&
			message.author === person &&
			!message.clientId.startsWith("start-")
		)
			replied = true;
	}
	const complete =
		!page.more &&
		page.missing === undefined &&
		(previous
			? previous.replied === false
			: (page.messages[0]?.seq ?? 1) === 1);
	return { answered, ...(replied || complete ? { replied } : {}) };
}

export interface FirstStartFacts {
	/** Every configured source was read, with no older conversations omitted. */
	read: boolean;
	/** Any known agent or kept conversation suppresses a second New invitation. */
	hasAgents: boolean;
	started: boolean;
	/** A reply already observed in this session, even if its row leaves the page. */
	replied?: boolean;
	rows: readonly { row: DirectConversation; facts?: FirstConversationFacts }[];
	/** Undefined while a connection cannot be ruled in or out. */
	phone?: boolean;
}

export function completedFirstStartHints(
	facts: FirstStartFacts,
): FirstStartHint[] {
	const answered = facts.rows.some((each) => each.facts?.answered);
	const replied =
		facts.replied || facts.rows.some((each) => each.facts?.replied);
	return [
		...(facts.started || answered || replied ? ["new" as const] : []),
		...(replied ? ["reply" as const] : []),
		...(facts.phone === true ? ["phone" as const] : []),
	];
}

export type FirstStartOffer =
	| { id: "new" }
	| { id: "phone" }
	| { id: "reply"; row: DirectConversation };

/** Dismissal never supplies the missing evidence for the next action. */
export function firstStartOffer(
	facts: FirstStartFacts,
	seen: readonly FirstStartHint[],
	view: { newOpen: boolean; conversations?: readonly string[] },
): FirstStartOffer | undefined {
	const completed = completedFirstStartHints(facts);
	if (completed.includes("reply"))
		return facts.phone === false && !seen.includes("phone")
			? { id: "phone" }
			: undefined;
	if (completed.includes("new")) {
		if (
			seen.includes("reply") ||
			!facts.read ||
			facts.rows.some((each) => each.facts?.replied === undefined)
		)
			return;
		const eligible = facts.rows.filter(
			({ row, facts: words }) =>
				words?.answered &&
				words.replied === false &&
				!view.conversations?.includes(row.key) &&
				row.with.some(
					(party) =>
						party.kind === "agent" && party.principal === row.newest.author,
				),
		);
		const waiting =
			eligible.find(({ row }) => row.unread > 0) ?? eligible[0];
		return waiting ? { id: "reply", row: waiting.row } : undefined;
	}
	if (facts.read && !facts.hasAgents && !view.newOpen && !seen.includes("new"))
		return { id: "new" };
}
