import type {
	AgentChatProjectedRow,
	AgentChatTranscriptBlock,
} from "@/lib/agents/chat/agentChatProjection";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

/** The code of the row in which Dure says that a message's delivery could
 * not be confirmed (`AGENT_INPUT_UNCONFIRMED_ERROR_CODE` in the backend). */
const DELIVERY_UNCONFIRMED_CODE = "agent_conversation_turn_unconfirmed";

/** Whether `row` is Dure's word that the delivery of the message it names
 * could not be confirmed (#4301): that message waited in the queue, joined a
 * running turn, and its provider never answered the hand-over. */
export function isDeliveryUnconfirmedRow({ item }: AgentTimelineRowV1): boolean {
	return (
		item.body.type === "error" &&
		item.body.code === DELIVERY_UNCONFIRMED_CODE &&
		item.clientMessageId !== null
	);
}

function isPersonMessageRow({ item }: AgentTimelineRowV1): boolean {
	return item.body.type === "message" && item.body.role === "user";
}

/** Puts Dure's word that a message's delivery could not be confirmed under
 * that message: the row leaves its place, wherever in the page the missing
 * answer became known, and the message carries the mark. Where the page does
 * not hold the message, the row stays and says so by itself. */
export function joinUnconfirmedDeliveries(
	blocks: AgentChatTranscriptBlock[],
): AgentChatTranscriptBlock[] {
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
	const joined = new Set([...named].filter((id) => shown.has(id)));
	if (joined.size === 0) return blocks;
	const of = ({ timeline }: AgentChatProjectedRow) =>
		timeline.item.clientMessageId !== null &&
		joined.has(timeline.item.clientMessageId);
	const join = (rows: readonly AgentChatProjectedRow[]) =>
		rows.flatMap((row): AgentChatProjectedRow[] => {
			if (!of(row)) return [row];
			if (isDeliveryUnconfirmedRow(row.timeline)) return [];
			return isPersonMessageRow(row.timeline)
				? [{ ...row, deliveryUnconfirmed: true }]
				: [row];
		});
	return blocks.flatMap((block): AgentChatTranscriptBlock[] => {
		if (block.kind === "row") {
			return of(block.row) ? join([block.row]).map((row) => ({ ...block, row })) : [block];
		}
		return [block.rows.some(of) ? { ...block, rows: join(block.rows) } : block];
	});
}
