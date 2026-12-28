import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	isDeliveryUnconfirmedRow,
	isPersonMessageRow,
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

/** Whether `body` is the row of a message its sender deleted, as the backend
 * gives it to a client: it stands where the message stood, without its
 * words. The row that only tells of the delete, where it happened, draws
 * nothing. */
export function isDeletedMessage(body: Body): boolean {
	if (body.type !== "provider_evidence" || !saysDeleted(body)) return false;
	const { value } = body;
	return (
		typeof value === "object" &&
		value !== null &&
		!Array.isArray(value) &&
		(value as Record<string, unknown>).message === true
	);
}

/** What the backend gives as deleted once a message is: the message itself,
 * and Dure's word that its delivery could not be confirmed. */
function readBeforeTheDelete(row: AgentTimelineRowV1): boolean {
	return isPersonMessageRow(row) || isDeliveryUnconfirmedRow(row);
}

/** Whether a live `after` delta tells of a delete that only a fresh `Tail`
 * read shows: the page holds a row of that message as it read before. The
 * backend alone knows where the message stands once it was given again, so
 * the page is not rewritten here. */
export function needsResetForDeletedMessage(
	rows: readonly AgentTimelineRowV1[],
	deltaRows: readonly AgentTimelineRowV1[],
): boolean {
	const deleted = new Set<string>();
	for (const { item } of deltaRows) {
		if (item.clientMessageId !== null && saysDeleted(item.body)) {
			deleted.add(item.clientMessageId);
		}
	}
	return (
		deleted.size > 0 &&
		rows.some(
			(row) =>
				deleted.has(row.item.clientMessageId ?? "") && readBeforeTheDelete(row),
		)
	);
}

/** Of two reads of one row, the one from after its message was deleted. */
export function reconcileDeletedMessageRow(
	left: AgentTimelineRowV1,
	right: AgentTimelineRowV1,
): AgentTimelineRowV1 | undefined {
	for (const [before, after] of [
		[left, right],
		[right, left],
	] as const) {
		if (
			saysDeleted(after.item.body) &&
			readBeforeTheDelete(before) &&
			after.item.itemId === before.item.itemId &&
			after.item.clientMessageId === before.item.clientMessageId
		) {
			return after;
		}
	}
	return undefined;
}
