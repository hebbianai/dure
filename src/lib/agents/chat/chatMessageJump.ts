import type { AgentChatTimelineItem } from "@/lib/agents/chat/agentChatTimelineItems";
import type {
	AgentTimelineRowV1,
	AgentTimelineSettledPageV1,
} from "@/lib/agents/chat/agentConversationContract";

export interface ChatMessageTarget {
	readonly timelineEpoch: string;
	readonly sequence: number;
	readonly itemId: string;
}

/** Where a requested message sits relative to the currently loaded timeline:
 * - `here`: present in the loaded page and ready to scroll into view.
 * - `earlier`: before the oldest loaded row, and the store holds older rows.
 * - `gone`: absent and no older rows can reach it (or the timeline epoch moved).
 * - `unread`: the conversation page has not loaded yet. */
export type AskedChatMessagePlace = "here" | "earlier" | "gone" | "unread";

function matchesChatMessageRow(
	row: AgentTimelineRowV1,
	target: ChatMessageTarget,
): boolean {
	if (row.item.itemId === target.itemId) return true;
	return (
		row.cursor.epoch === target.timelineEpoch &&
		row.cursor.sequence === target.sequence
	);
}

export function askedChatMessagePlace(
	page: AgentTimelineSettledPageV1 | undefined,
	target: ChatMessageTarget,
): AskedChatMessagePlace {
	if (!page) return "unread";
	if (page.rows.some((row) => matchesChatMessageRow(row, target))) {
		return "here";
	}
	if (page.binding.timelineEpoch !== target.timelineEpoch) {
		return "gone";
	}
	const oldestSequence = page.rows[0]?.cursor.sequence;
	if (
		page.hasMore &&
		(oldestSequence === undefined || target.sequence < oldestSequence)
	) {
		return "earlier";
	}
	return "gone";
}

/** Resolves the virtual timeline item key (`history:<item.key>`) that renders
 * the target message row, so `AgentChatVirtualTimeline.showRow` scrolls to the
 * exact row with its surrounding replies visible. */
export function chatTimelineItemKeyForMessage(
	items: readonly AgentChatTimelineItem[],
	target: ChatMessageTarget,
): string | undefined {
	for (const item of items) {
		const { segment } = item;
		if (!segment) continue;
		if (
			segment.kind === "single" &&
			matchesChatMessageRow(segment.row.timeline, target)
		) {
			return `history:${item.key}`;
		}
		if (
			segment.kind === "tools" &&
			segment.rows.some((row) => matchesChatMessageRow(row.timeline, target))
		) {
			return `history:${item.key}`;
		}
	}
	return undefined;
}
