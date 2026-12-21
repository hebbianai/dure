import type { DragEvent, MouseEvent } from "react";
import { carryWorkConversation } from "@/lib/work/workConversationDrag";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

/** What a row of the new Work screen's list (#2651) takes to open beside
 * the open conversations, for its button: a click with the platform's key
 * held, as a pick among rows reads it (rowPicks), and a drag into the main
 * area. Any other click shows the row in the selected place. */
export function useOpenBesideRow(key: string) {
	const select = useWorkConversationStore((state) => state.select);
	const openBeside = useWorkConversationStore((state) => state.openBeside);
	const drag = useWorkConversationStore((state) => state.drag);
	return {
		draggable: true,
		onClick(event: MouseEvent) {
			if (event.metaKey || event.ctrlKey) openBeside(key);
			else select(key);
		},
		onDragStart(event: DragEvent) {
			carryWorkConversation(event.dataTransfer, key);
			drag(key);
		},
		onDragEnd() {
			drag(null);
		},
	};
}
