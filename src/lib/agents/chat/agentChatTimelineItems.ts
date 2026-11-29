import {
	type AgentChatBlockSegment,
	type AgentChatRowSegment,
	type AgentChatTranscriptBlock,
	type AgentChatTurnBlock,
	segmentAgentChatRows,
	segmentTranscriptBlocks,
} from "@/lib/agents/chat/agentChatProjection";

export interface AgentChatTimelineItem {
	key: string;
	/** What the item draws. Only a finished turn that holds no rows has none:
	 * its item is the turn's footer alone. */
	segment: AgentChatRowSegment | null;
	/** The turn the item belongs to; none for a standalone block. */
	turn: AgentChatTurnBlock | null;
	/** The item ends a finished turn: it carries the turn's footer, so the
	 * footer takes no row of its own. */
	closesTurn: boolean;
	/** What separates the item from the next: the row gap between rows of
	 * one turn, or the turn separation that ends a turn or a block outside
	 * any. */
	gap: "row" | "turn";
}

/** A turn can itself be arbitrarily long. Window its message/tool segments;
 * the last one closes a finished turn, its footer's copy action backed by the
 * complete projected turn. Rows whose turn the page does not hold read as one
 * group the same way: a row apart, the last ending with the separation. */
export function agentChatTimelineItems(
	transcript: readonly AgentChatTranscriptBlock[],
): AgentChatTimelineItem[] {
	const entries = segmentTranscriptBlocks(transcript);
	return entries.flatMap((entry, index): AgentChatTimelineItem[] => {
		let segment: AgentChatRowSegment;
		if (entry.kind === "tools") {
			segment = { kind: "tools", key: entry.key, rows: entry.rows };
		} else if (entry.block.kind === "row") {
			segment = { kind: "single", key: entry.block.key, row: entry.block.row };
		} else {
			return turnItems(entry.block);
		}
		const grouped = partial(entry) && partial(entries[index + 1]);
		return [
			{
				key: segment.key,
				segment,
				turn: null,
				closesTurn: false,
				gap: grouped ? "row" : "turn",
			},
		];
	});
}

function turnItems(turn: AgentChatTurnBlock): AgentChatTimelineItem[] {
	const segments = segmentAgentChatRows(turn.rows);
	const closes = turn.state !== "active";
	if (closes && segments.length === 0) {
		return [
			{
				key: `footer:${turn.key}`,
				segment: null,
				turn,
				closesTurn: true,
				gap: "turn",
			},
		];
	}
	return segments.map((segment, index) => {
		const closesTurn = closes && index === segments.length - 1;
		return {
			key: segment.key,
			segment,
			turn,
			closesTurn,
			gap: closesTurn ? "turn" : "row",
		};
	});
}

function partial(entry: AgentChatBlockSegment | undefined): boolean {
	if (!entry) return false;
	return entry.kind === "tools"
		? entry.partial
		: entry.block.kind === "row" && entry.block.partial;
}
