// The catch-up after the app was closed or a watch gap (#1631): what came
// while this app was not watching and still waits for the person. Where to
// read for it follows this computer's marks (`chatAlertMarks.ts`) and the
// person's read position; what alerts follows the live rule.
import { type ChatAlertCandidate, listedAlert } from "@/lib/team/chatAlerts";
import type { AlertMarks } from "@/lib/team/chatAlertMarks";
import type { WorkspaceState } from "@/lib/team/client/workspaceState";
import type { ConversationId, TeamMessage } from "@/lib/team/teamModel";
import { unreadForPerson } from "@/lib/team/teamUnread";

/** The most conversations one catch-up reads; the rest are counted from
 * the list. */
export const MAX_CAUGHT_UP = 20;
/** The newest messages a catch-up reads in one conversation. */
export const CAUGHT_UP_PAGE = 50;

/** One conversation to read, past `after`. */
export interface CatchUpRead {
	conversation: ConversationId;
	after: number;
}

export interface CatchUpPlan {
	reads: CatchUpRead[];
	/** What waits in the conversations past `MAX_CAUGHT_UP`, as the list
	 * counts it. */
	rest: { messages: number; conversations: number };
}

/** Each conversation marked at its newest message: a first run's marks,
 * and a done catch-up's. */
export function newestMarks(
	state: WorkspaceState,
): Map<ConversationId, number> {
	return new Map(
		[...state.listed].map(([id, listed]) => [id, listed.conversation.lastSeq]),
	);
}

/** Where a catch-up reads: each listed conversation, in the list's order,
 * with messages past both its mark and the person's read position and
 * something there for the person, as the unread count has it. One with no
 * mark counts from the read position. */
export function catchUpPlan(
	state: WorkspaceState,
	marks: AlertMarks,
	nowMs: number,
): CatchUpPlan {
	const reads: CatchUpRead[] = [];
	const rest = { messages: 0, conversations: 0 };
	for (const [conversation, listed] of state.listed) {
		const after = Math.max(marks.get(conversation) ?? 0, listed.lastReadSeq);
		const newer = listed.conversation.lastSeq - after;
		if (newer <= 0) continue;
		const waiting = Math.min(unreadForPerson(listed, nowMs), newer);
		if (waiting === 0) continue;
		if (reads.length < MAX_CAUGHT_UP) reads.push({ conversation, after });
		else {
			rest.messages += waiting;
			rest.conversations += 1;
		}
	}
	return { reads, rest };
}

/** What one read page brings past `after` that alerts the person, by the
 * live rule as `state` reads now. */
export function caughtUpAlerts(
	messages: readonly TeamMessage[],
	after: number,
	state: WorkspaceState,
	nowMs: number,
): ChatAlertCandidate[] {
	return messages.flatMap((message) =>
		message.seq > after ? (listedAlert(message, state, nowMs) ?? []) : [],
	);
}
