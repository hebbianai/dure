import {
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
	 * footer takes no row of its own, and the separation to the next block. */
	closesTurn: boolean;
}

/** A turn can itself be arbitrarily long. Window its message/tool segments;
 * the last one closes a finished turn, its footer's copy action backed by the
 * complete projected turn. */
export function agentChatTimelineItems(
	transcript: readonly AgentChatTranscriptBlock[],
): AgentChatTimelineItem[] {
	return segmentTranscriptBlocks(transcript).flatMap(
		(entry): AgentChatTimelineItem[] => {
			if (entry.kind === "tools") {
				return [standalone(entry)];
			}
			if (entry.block.kind === "row") {
				const { key, row } = entry.block;
				return [standalone({ kind: "single", key, row })];
			}
			const turn = entry.block;
			const segments = segmentAgentChatRows(turn.rows);
			const closes = turn.state !== "active";
			if (closes && segments.length === 0) {
				return [
					{ key: `footer:${turn.key}`, segment: null, turn, closesTurn: true },
				];
			}
			return segments.map((segment, index) => ({
				key: segment.key,
				segment,
				turn,
				closesTurn: closes && index === segments.length - 1,
			}));
		},
	);
}

function standalone(segment: AgentChatRowSegment): AgentChatTimelineItem {
	return { key: segment.key, segment, turn: null, closesTurn: false };
}
