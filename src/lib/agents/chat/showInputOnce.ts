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
 * Dure queues that message as the turn fails, so only a copy queued after
 * the failure counts: an older backend's earlier retry under the same ID is
 * given by no reader. And a copy that left the queue unsent, taken back by
 * its person or dropped, shows nowhere else. Either way the cut turn stays as
 * it was.
 *
 * Where Dure could not tell whether the agent had begun on the message, the
 * copy is Dure's notice of the cut with the message inside it. Those words
 * are the agent's: the turn that runs the copy shows the message as its
 * person wrote it, while the page holds the row that says so.
 *
 * The phone hub leaves the same rows out (`dure_app::input_shown_once`), held
 * with this rule to `crates/dure-app/testdata/input-shown-once-v1.json`. */
export function showInputOnce(
	rows: readonly AgentTimelineRowV1[],
	queued: readonly { clientMessageId: string }[],
): InputShownOnce {
	// First IDs of all input that waits, or waited, again.
	const copies = new Set<string>();
	// The failure row of each turn its runtime's replacement cut, by message.
	const failed = new Map<string, string>();
	// Of those messages, the ones whose copy, queued since, still waits or
	// ran, as its newest queue row says.
	const given = new Set<string>();
	// What began each turn, as it was first written, by its ID.
	const written = new Map<string, string>();
	for (const { item } of rows) {
		const { body, clientMessageId } = item;
		if (!clientMessageId) continue;
		if (
			body.type === "lifecycle" &&
			body.state === "turn_failed" &&
			body.detail === "runtime_replaced"
		) {
			failed.set(clientMessageId, item.itemId);
		} else if (body.type === "queued_input") {
			const first = firstId(clientMessageId);
			if (first === undefined) continue;
			copies.add(first);
			if (!failed.has(first)) continue;
			if (body.state === "canceled") given.delete(first);
			else given.add(first);
		} else if (body.type === "message" && body.role === "user") {
			if (!written.has(clientMessageId))
				written.set(clientMessageId, body.markdown);
		}
	}
	// The queue holds only what a reader gives.
	for (const input of queued) {
		const first = firstId(input.clientMessageId);
		if (first === undefined) continue;
		copies.add(first);
		if (failed.has(first)) given.add(first);
	}
	const shown = ({ item: { body, clientMessageId } }: AgentTimelineRowV1) => {
		if (!clientMessageId || !copies.has(clientMessageId)) return true;
		if (body.type === "notice")
			return (
				body.notice.kind !== "remote_message" &&
				body.notice.kind !== "child_results" &&
				body.notice.kind !== "account_move"
			);
		return !(
			given.has(clientMessageId) &&
			((body.type === "lifecycle" && body.state === "turn_started") ||
				(body.type === "message" && body.role === "user"))
		);
	};
	const asWritten = (row: AgentTimelineRowV1): AgentTimelineRowV1 => {
		const { body, clientMessageId } = row.item;
		if (body.type !== "message" || body.role !== "user" || !clientMessageId)
			return row;
		const first = firstId(clientMessageId);
		const text =
			first !== undefined && given.has(first) ? written.get(first) : undefined;
		return text === undefined ||
			text === body.markdown ||
			!body.markdown.includes(text)
			? row
			: { ...row, item: { ...row.item, body: { ...body, markdown: text } } };
	};
	return {
		rows: copies.size === 0 ? rows : rows.filter(shown).map(asWritten),
		queuedAgainRows: new Set(
			[...given].flatMap((message) => failed.get(message) ?? []),
		),
	};
}
