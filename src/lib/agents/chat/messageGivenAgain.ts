import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

/** What ends the second ID under which Dure queues input again
 * (`dure_app::refused_steer_queue_id`). */
const AGAIN = "-queued";

/** A page that shows once the input it holds under two IDs. */
export interface InputShownOnce {
	rows: readonly AgentTimelineRowV1[];
	/** Item IDs of the rows that read as "its message was queued again": each
	 * is the failure of a turn that shows as that row alone. */
	queuedAgain: ReadonlySet<string>;
}

/** Shows once the input Dure queued again under its second ID.
 *
 * Dure does that when a turn did not take its input: a notice whose steer was
 * refused, and the message of a turn whose provider ended before reading it
 * (#3633). The journal keeps the first row. The conversation shows the words
 * where they wait and then run, also once they left the queue and only its
 * state row remains. So the first notice leaves the page, and so do the start
 * and the message of the turn that was cut, which shows as its failure row
 * alone. What else that turn held stays. */
export function showInputOnce(
	rows: readonly AgentTimelineRowV1[],
	queued: readonly { clientMessageId: string }[],
): InputShownOnce {
	const again = new Set(
		[
			...rows.flatMap(({ item }) =>
				item.body.type === "queued_input" && item.clientMessageId
					? [item.clientMessageId]
					: [],
			),
			...queued.map((input) => input.clientMessageId),
		].flatMap((id) => (id.endsWith(AGAIN) ? [id.slice(0, -AGAIN.length)] : [])),
	);
	const queuedAgain = new Set<string>();
	if (again.size === 0) return { rows, queuedAgain };
	const cut = new Set<string>();
	for (const { item } of rows) {
		if (
			item.body.type === "lifecycle" &&
			item.body.state === "turn_failed" &&
			item.body.detail === "runtime_replaced" &&
			item.clientMessageId &&
			again.has(item.clientMessageId)
		) {
			cut.add(item.clientMessageId);
			queuedAgain.add(item.itemId);
		}
	}
	return {
		rows: rows.filter(({ item: { body, clientMessageId } }) => {
			if (!clientMessageId || !again.has(clientMessageId)) return true;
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
		queuedAgain,
	};
}
