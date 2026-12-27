import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

/** What the join reads of a projected row (`AgentChatProjectedRow`). */
interface Row {
	timeline: AgentTimelineRowV1;
	deliveryUnconfirmed?: true;
}

/** What it reads of a transcript block (`AgentChatTranscriptBlock`). */
type Block = { kind: "turn"; rows: Row[] } | { kind: "row"; row: Row };

/** The code of the row in which Dure says that a message's delivery could
 * not be confirmed (`AGENT_INPUT_UNCONFIRMED_ERROR_CODE` in the backend). */
const DELIVERY_UNCONFIRMED_CODE = "agent_conversation_turn_unconfirmed";

/** Whether `row` is Dure's word that the delivery of the message it names
 * could not be confirmed (#4301): that message waited in the queue, and its
 * provider never answered when Dure handed it over, to a running turn or as
 * a turn of its own. */
export function isDeliveryUnconfirmedRow({ item }: AgentTimelineRowV1): boolean {
	return (
		item.body.type === "error" &&
		item.body.code === DELIVERY_UNCONFIRMED_CODE &&
		item.clientMessageId !== null
	);
}

/** Whether `row` is a message a person's bubble shows. */
export function isPersonMessageRow({ item }: AgentTimelineRowV1): boolean {
	return item.body.type === "message" && item.body.role === "user";
}

/** Puts Dure's word that a message's delivery could not be confirmed under
 * that message: the row leaves its place, wherever in the page the missing
 * answer became known, and the message carries the mark. Where the page does
 * not hold the message, or holds it as something other than a person's
 * bubble, the row stays and carries the mark itself: it says so alone.
 *
 * A conversation in a cloud (`place`) keeps the row as its backend wrote
 * it: its cloud may hold what this conversation does not show, so the
 * sentence would send its person to the wrong place. */
export function joinUnconfirmedDeliveries<B extends Block>(
	blocks: B[],
	place?: { kind: string } | null,
): B[] {
	if (place?.kind === "cloud") return blocks;
	const named = new Set<string>();
	const shown = new Set<string>();
	for (const block of blocks) {
		for (const { timeline } of block.kind === "turn" ? block.rows : [block.row]) {
			const id = timeline.item.clientMessageId;
			if (id === null) continue;
			if (isDeliveryUnconfirmedRow(timeline)) named.add(id);
			else if (isPersonMessageRow(timeline)) shown.add(id);
		}
	}
	if (named.size === 0) return blocks;
	const isWord = ({ timeline }: Row) => isDeliveryUnconfirmedRow(timeline);
	const isNamed = ({ timeline }: Row) =>
		timeline.item.clientMessageId !== null &&
		named.has(timeline.item.clientMessageId) &&
		isPersonMessageRow(timeline);
	const join = (row: Row): Row[] => {
		if (isWord(row)) {
			return shown.has(row.timeline.item.clientMessageId ?? "")
				? []
				: [{ ...row, deliveryUnconfirmed: true }];
		}
		return isNamed(row) ? [{ ...row, deliveryUnconfirmed: true }] : [row];
	};
	const touched = (row: Row) => isWord(row) || isNamed(row);
	return blocks.flatMap((block): B[] => {
		if (block.kind === "row") {
			return touched(block.row)
				? join(block.row).map((row) => ({ ...block, row }))
				: [block];
		}
		return [
			block.rows.some(touched)
				? { ...block, rows: block.rows.flatMap(join) }
				: block,
		];
	});
}
