import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	isDeliveryConfirmedRow,
	isDeliveryUnconfirmedRow,
} from "@/lib/agents/chat/unconfirmedDelivery";

type Body = AgentTimelineRowV1["item"]["body"];

/** Whether `body` says that the sender of the message it names deleted it
 * (`agent_deleted_messages.rs` in the backend's store, #5097). */
function saysDeleted(body: Body): boolean {
	return (
		body.type === "provider_evidence" &&
		body.namespace === "dure.delivery" &&
		body.kind === "deleted"
	);
}

/** The message that `row` says its sender deleted, by its client message ID;
 * none for any other row. */
export function deletedMessageId({
	item,
}: {
	readonly item: Pick<AgentTimelineRowV1["item"], "body" | "clientMessageId">;
}): string | undefined {
	return item.clientMessageId !== null && saysDeleted(item.body)
		? item.clientMessageId
		: undefined;
}

/** Whether `body` says so in the place of the row that `was` there before
 * the delete: the backend gives a client that row as the fact. */
function standsFor(body: Body, was: "message" | "unconfirmed"): boolean {
	if (body.type !== "provider_evidence" || !saysDeleted(body)) return false;
	const { value } = body;
	return (
		typeof value === "object" &&
		value !== null &&
		!Array.isArray(value) &&
		(value as Record<string, unknown>)[was] === true
	);
}

/** Whether `body` is the row of a message its sender deleted, as the backend
 * gives it to a client: it stands where the message stood, without its
 * words. The row that only tells of the delete, where it happened, draws
 * nothing. */
export function isDeletedMessage(body: Body): boolean {
	return standsFor(body, "message");
}

/** Whether `body` is Dure's word that a message's delivery could not be
 * confirmed, as the backend gives it once that message was deleted. It draws
 * nothing. A failed turn that the message began still reads from it why it
 * failed (`turnFailureCause`). */
export function saidUnconfirmedOfDeleted(body: Body): boolean {
	return standsFor(body, "unconfirmed");
}

/** What the backend gives as deleted once a message is: the person's message
 * itself, and Dure's word that its delivery could not be confirmed. It leaves
 * every other row as it is, also a notice that holds another agent's message
 * (`show_on` in the store's `agent_deleted_messages.rs`). */
function readBeforeTheDelete(row: AgentTimelineRowV1): boolean {
	const { body } = row.item;
	return (
		(body.type === "message" && body.role === "user") ||
		isDeliveryUnconfirmedRow(row)
	);
}

/** Whether a live `after` delta tells of a delete that only a fresh `Tail`
 * read shows: the page holds a row of that message as it read before. The
 * backend alone knows where the message stands once it was given again, so
 * the page is not rewritten here. */
export function needsResetForDeletedMessage(
	rows: readonly AgentTimelineRowV1[],
	deltaRows: readonly AgentTimelineRowV1[],
): boolean {
	const deleted = new Set(
		deltaRows.flatMap((row) => deletedMessageId(row) ?? []),
	);
	return (
		deleted.size > 0 &&
		rows.some(
			(row) =>
				deleted.has(row.item.clientMessageId ?? "") && readBeforeTheDelete(row),
		)
	);
}

/** Of two reads of one row that differ by what became of its message, the
 * later one. The row reads as deleted once the message is. A message's first
 * row stops being its place once a turn's row shows its copy. And the row
 * that said its delivery could not be confirmed reads as confirmed once its
 * provider names the message. */
export function reconcileDeletedMessageRow(
	left: AgentTimelineRowV1,
	right: AgentTimelineRowV1,
): AgentTimelineRowV1 | undefined {
	if (
		left.item.itemId !== right.item.itemId ||
		left.item.clientMessageId !== right.item.clientMessageId
	) {
		return undefined;
	}
	for (const [before, after] of [
		[left, right],
		[right, left],
	] as const) {
		const [was, is] = [before.item.body, after.item.body];
		if (
			(saysDeleted(is) && readBeforeTheDelete(before)) ||
			(isDeletedMessage(was) && saysDeleted(is) && !isDeletedMessage(is)) ||
			(saidUnconfirmedOfDeleted(was) && isDeliveryConfirmedRow(after))
		) {
			return after;
		}
	}
	return undefined;
}
