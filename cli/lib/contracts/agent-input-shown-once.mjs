import { cutNoticeMessages } from "./prompt-attachments.mjs";

/** What ends the second ID under which Dure queues input again
 * (`dure_app::refused_steer_queue_id`). */
const SECOND_ID_SUFFIX = "-queued";

/** The first ID of input that waits, or waited, under the second ID `id`. */
export function firstId(id) {
	return id.endsWith(SECOND_ID_SUFFIX)
		? id.slice(0, -SECOND_ID_SUFFIX.length)
		: undefined;
}

/** Whether `body` is a notice of Dure's own of a kind Dure gives again under
 * a second ID (`AgentNoticeKindV1::given_again` in dure-app). */
function noticeGivenAgain(body) {
	return (
		body.type === "notice" &&
		(body.notice.kind === "remote_message" ||
			body.notice.kind === "child_results" ||
			body.notice.kind === "account_move" ||
			body.notice.kind === "lost_answer" ||
			body.notice.kind === "cut_turn")
	);
}

/** Shows once the input Dure queued again under its second ID.
 *
 * Dure does that when a turn did not take its input: a notice or a person's
 * message whose steer was refused, and the message of a turn whose provider
 * ended before reading it (#3633). The journal keeps the first row. The
 * conversation shows the words where they wait and then run, also once they
 * left the queue and only its state row remains. So the refused steer leaves
 * the turn it joined, and so do the start and the message of the turn that
 * was cut: of that turn only its failure row shows, below the row of the
 * session's exit. A provider that came back may say again that the turn
 * ended, as stopped: that row leaves too, for nobody stopped it. What else
 * the turn held stays.
 *
 * A person's message is a refused steer where it joined a turn it did not
 * begin and waits, or waited, under its second ID since: it stays out
 * whatever became of that copy, for its agent never had it there. One that
 * began its turn, as the turn's start row on the page says, stays, whatever
 * an older backend queued under its second ID.
 *
 * A message steered into that turn went unread with the one that began it,
 * and Dure queues each again: a steered one whose copy waits or ran leaves
 * the page as well. The turn is one line only where the copy of the message
 * that began it does. A notice of Dure's own in such a turn is one of its
 * messages.
 *
 * Where Dure could not tell whether the agent had begun on the messages, the
 * copy is its notice of the cut with them inside it, under the second ID of
 * the first one it holds: the one that began the turn, unless its sender
 * deleted that one meanwhile. Where that notice holds more than one message
 * it is the copy of each message of the turn: one steered into the turn has
 * none of its own, and leaves the page once the notice runs.
 *
 * Dure queues that message as the turn fails, so only a copy queued after
 * the failure counts: an older backend's earlier retry under the same ID is
 * given by no reader. And a copy that left the queue unsent, taken back by
 * its person or dropped, shows nowhere else. Either way the cut turn stays as
 * it was, a notice in it too, and a steer refused in it before the cut stays
 * out.
 *
 * The desktop chat and `dure transcript` read the rule from here. The phone
 * hub leaves the same rows out (`dure_app::input_shown_once`), held with this
 * rule to `crates/dure-app/testdata/input-shown-once-v1.json`. */
export function showInputOnce(rows, queued) {
	// First IDs of all input that waits, or waited, again.
	const copies = new Set();
	// The failure row of each turn its runtime's replacement cut, by the
	// message that began it and by each steered into it.
	const failed = new Map();
	// Those failure rows, with the message that began the turn.
	const began = new Map();
	// The messages of each turn that has not been cut so far.
	const messages = new Map();
	// Of those messages, the ones whose copy, queued since, still waits or
	// ran, as its newest queue row says.
	const given = new Set();
	// The messages that began a turn, and a person's that joined one since.
	const started = new Set();
	const steered = new Set();
	// Of those steered, the ones whose provider refused the steer: a copy was
	// queued while no failure of the turn's was known.
	const refused = new Set();
	for (const { item } of rows) {
		const { body, clientMessageId, turnId } = item;
		if (!clientMessageId) continue;
		if (body.type === "lifecycle" && body.state === "turn_started") {
			started.add(clientMessageId);
		} else if (
			body.type === "lifecycle" &&
			body.state === "turn_failed" &&
			body.detail === "runtime_replaced"
		) {
			began.set(item.itemId, clientMessageId);
			const held = (turnId && messages.get(turnId)) || [];
			if (turnId) messages.delete(turnId);
			for (const message of [clientMessageId, ...held])
				failed.set(message, item.itemId);
		} else if (
			(body.type === "message" && body.role === "user") ||
			noticeGivenAgain(body)
		) {
			// Dure's notice of a cut that holds more than one message is the copy
			// of each message of the turn it tells of.
			const failure =
				body.type === "message" &&
				cutNoticeMessages(body.markdown).length > 1
					? failed.get(firstId(clientMessageId) ?? "")
					: undefined;
			if (failure !== undefined)
				for (const [message, of] of failed)
					if (of === failure) {
						copies.add(message);
						given.add(message);
					}
			if (!turnId) continue;
			if (body.type === "message" && !started.has(clientMessageId))
				steered.add(clientMessageId);
			const held = messages.get(turnId);
			if (held) held.push(clientMessageId);
			else messages.set(turnId, [clientMessageId]);
		} else if (body.type === "queued_input") {
			const first = firstId(clientMessageId);
			if (first === undefined) continue;
			copies.add(first);
			// A refused steer waits by the refusal, not by a cut of its turn:
			// what becomes of its copy after one changes nothing.
			if (refused.has(first)) continue;
			if (!failed.has(first)) {
				if (steered.has(first)) refused.add(first);
				continue;
			}
			if (body.state === "canceled") {
				given.delete(first);
				copies.delete(first);
			} else given.add(first);
		}
	}
	// The queue holds only what a reader gives.
	for (const input of queued) {
		const first = firstId(input.clientMessageId);
		if (first === undefined) continue;
		copies.add(first);
		if (refused.has(first)) continue;
		if (failed.has(first)) given.add(first);
		else if (steered.has(first)) refused.add(first);
	}
	const shown = ({ item: { body, clientMessageId } }) => {
		if (!clientMessageId || !copies.has(clientMessageId)) return true;
		if (body.type === "notice") return !noticeGivenAgain(body);
		if (refused.has(clientMessageId))
			return !(body.type === "message" && body.role === "user");
		return !(
			given.has(clientMessageId) &&
			((body.type === "lifecycle" &&
				(body.state === "turn_started" || body.state === "turn_canceled")) ||
				(body.type === "message" && body.role === "user"))
		);
	};
	// A turn is one line only where the message that began it is given.
	const queuedAgainRows = new Map();
	for (const message of given) {
		const failure = failed.get(message);
		if (failure === undefined || !given.has(began.get(failure) ?? "")) continue;
		queuedAgainRows.set(failure, (queuedAgainRows.get(failure) ?? 0) + 1);
	}
	return { rows: copies.size === 0 ? rows : rows.filter(shown), queuedAgainRows };
}

const NONE = new Set();

/** The rows of `rows` that `showInputOnce` leaves out for a reader that shows
 * no queue, as `dure transcript` is. Such a reader prints input only where a
 * row of its own stands, so it reads no row of the queue: a copy counts once
 * a row of its own is among `rows`, under its second ID or, where a steer of
 * it was refused and it waited again, under the ID after that. A copy that
 * still waits, or left the queue unsent, leaves its input where its person
 * sent it.
 *
 * A refused steer of Dure's notice has no row of its own: the store's read
 * gives evidence in its place. A refused steer of a person's message keeps
 * its row, and the message prints there until a turn takes its copy. */
export function inputTakenAgain(rows) {
	// Second IDs an older backend queued for input its provider may have
	// taken: no copy, as the evidence the store's read gives for them says.
	const unconfirmed = new Set();
	// What a turn took, as the queue of a reader that shows one would name it.
	const took = [];
	for (const { item } of rows) {
		const { body, clientMessageId } = item;
		if (typeof clientMessageId !== "string") continue;
		if (
			body.type === "provider_evidence" &&
			body.namespace === "dure.delivery" &&
			body.kind === "unconfirmed"
		)
			unconfirmed.add(clientMessageId);
		const input =
			(body.type === "message" && body.role === "user") ||
			noticeGivenAgain(body);
		if (!input) continue;
		for (let id = clientMessageId; firstId(id) !== undefined; id = firstId(id))
			if (!unconfirmed.has(id)) took.push({ clientMessageId: id });
	}
	if (took.length === 0) return NONE;
	const read = rows.filter(({ item }) => item.body.type !== "queued_input");
	const shown = showInputOnce(read, took).rows;
	if (shown.length === read.length) return NONE;
	const kept = new Set(shown);
	return new Set(read.filter((row) => !kept.has(row)));
}
