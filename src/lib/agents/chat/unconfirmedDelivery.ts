import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";

/** What the join reads of a projected row (`AgentChatProjectedRow`). */
interface Row {
	key: string;
	timeline: AgentTimelineRowV1;
}

/** What it reads of a transcript block (`AgentChatTranscriptBlock`). */
type Block = { kind: "turn"; rows: Row[] } | { kind: "row"; row: Row };

/** The code of the row in which Dure says that a message's delivery could
 * not be confirmed (`AGENT_INPUT_UNCONFIRMED_ERROR_CODE` in the backend). */
const DELIVERY_UNCONFIRMED_CODE = "agent_conversation_turn_unconfirmed";

/** Whether `row` is Dure's word that the delivery of the message it names
 * could not be confirmed (#4301): that message waited in the queue, and its
 * provider never answered when Dure handed it over. The phone's chat asks
 * this of its own rows. */
export function isDeliveryUnconfirmedRow({
	item,
}: {
	readonly item: Pick<AgentTimelineRowV1["item"], "body" | "clientMessageId">;
}): boolean {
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

const NOWHERE: ReadonlySet<string> = new Set();

/** Puts Dure's word that a message's delivery could not be confirmed under
 * that message: the row leaves its place, wherever in the page the missing
 * answer became known, and `under` holds the key of the message's row. Where
 * the page does not hold the message, or holds it as something other than a
 * person's bubble, the row stays and `under` holds its own key: it says so
 * alone.
 *
 * A conversation in a cloud (`place`) keeps the row as its backend wrote
 * it: its cloud may hold what this conversation does not show, so the
 * sentence would send its person to the wrong place. */
export function joinUnconfirmedDeliveries<B extends Block>(
	blocks: B[],
	place?: { kind: string } | null,
): { blocks: B[]; under: ReadonlySet<string> } {
	if (place?.kind === "cloud") return { blocks, under: NOWHERE };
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
	if (named.size === 0) return { blocks, under: NOWHERE };
	const under = new Set<string>();
	/** Whether the row stays where it is; a row the line stands under is noted. */
	const stays = ({ key, timeline }: Row): boolean => {
		const id = timeline.item.clientMessageId;
		if (id === null || !named.has(id)) return true;
		if (isDeliveryUnconfirmedRow(timeline)) {
			if (shown.has(id)) return false;
			under.add(key);
		} else if (isPersonMessageRow(timeline)) under.add(key);
		return true;
	};
	const joined = blocks.flatMap((block): B[] => {
		if (block.kind === "row") return stays(block.row) ? [block] : [];
		const rows = block.rows.filter(stays);
		return [rows.length === block.rows.length ? block : { ...block, rows }];
	});
	return { blocks: joined, under };
}
