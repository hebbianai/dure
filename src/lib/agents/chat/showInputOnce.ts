import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

/** What ends the second ID under which Dure queues input again
 * (`dure_app::refused_steer_queue_id`). */
const SECOND_ID_SUFFIX = "-queued";

/** The first ID of input that waits, or waited, under the second ID `id`. */
function firstId(id: string): string | undefined {
	return id.endsWith(SECOND_ID_SUFFIX)
		? id.slice(0, -SECOND_ID_SUFFIX.length)
		: undefined;
}

/** A page that shows once the input it holds under two IDs. */
export interface InputShownOnce {
	rows: readonly AgentTimelineRowV1[];
	/** Item IDs of the failure rows that say "its message was queued again":
	 * each is all that shows of the turn it failed. */
	queuedAgainRows: ReadonlySet<string>;
}

/** Shows once the input Dure queued again under its second ID.
 *
 * Dure does that when a turn did not take its input: a notice whose steer was
 * refused, and the message of a turn whose provider ended before reading it
 * (#3633). The journal keeps the first row. The conversation shows the words
 * where they wait and then run, also once they left the queue and only its
 * state row remains. So the first notice leaves the page, and so do the start
 * and the message of the turn that was cut: of that turn only its failure row
 * shows, below the row of the session's exit. What else the turn held stays.
 *
 * A message its person took back out of the queue shows nowhere else, so its
 * cut turn stays as it was. */
export function showInputOnce(
	rows: readonly AgentTimelineRowV1[],
	queued: readonly { clientMessageId: string }[],
): InputShownOnce {
	// Each first ID with whether its copy still waits or ran, as its newest
	// queue row says.
	const copies = new Map<string, boolean>();
	for (const { item } of rows) {
		if (item.body.type !== "queued_input" || !item.clientMessageId) continue;
		const first = firstId(item.clientMessageId);
		if (first !== undefined) copies.set(first, item.body.state !== "canceled");
	}
	for (const input of queued) {
		const first = firstId(input.clientMessageId);
		if (first !== undefined) copies.set(first, true);
	}
	const queuedAgainRows = new Set<string>();
	if (copies.size === 0) return { rows, queuedAgainRows };
	const cut = new Set<string>();
	for (const { item } of rows) {
		if (
			item.body.type === "lifecycle" &&
			item.body.state === "turn_failed" &&
			item.body.detail === "runtime_replaced" &&
			item.clientMessageId &&
			copies.get(item.clientMessageId)
		) {
			cut.add(item.clientMessageId);
			queuedAgainRows.add(item.itemId);
		}
	}
	return {
		rows: rows.filter(({ item: { body, clientMessageId } }) => {
			if (!clientMessageId || !copies.has(clientMessageId)) return true;
			if (body.type === "notice")
				return (
					body.notice.kind !== "remote_message" &&
					body.notice.kind !== "child_results" &&
					body.notice.kind !== "account_move"
				);
			return !(
				cut.has(clientMessageId) &&
				((body.type === "lifecycle" && body.state === "turn_started") ||
					(body.type === "message" && body.role === "user"))
			);
		}),
		queuedAgainRows,
	};
}
