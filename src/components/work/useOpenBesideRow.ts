import type { DragEvent, MouseEvent } from "react";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { openWorkRowBeside } from "@/lib/work/openWorkRowBeside";
import { carryWorkConversation } from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** What a row of the new Work screen's list (#2651) takes to open beside
 * the open conversations, for its button: a click with the platform's key
 * held, as a pick among rows reads it (rowPicks), and a drag into the main
 * area. Any other click is the row's own (`onSelect`). */
export function useOpenBesideRow(row: WorkConversationRow, onSelect: () => void) {
	const drag = useWorkConversationStore((state) => state.drag);
	return {
		draggable: true,
		onClick(event: MouseEvent) {
			if (event.metaKey || event.ctrlKey) openWorkRowBeside(row);
			else onSelect();
		},
		onDragStart(event: DragEvent) {
			carryWorkConversation(event.dataTransfer, row.key);
			drag(row.key);
		},
		onDragEnd() {
			drag(null);
		},
	};
}
