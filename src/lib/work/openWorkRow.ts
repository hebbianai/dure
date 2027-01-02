// Opens one of Work's rows from outside Work's screen (#3098): the menu bar
// item's rows, and the quick message box's agents whose own box only Work
// shows.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkStartQueueStore } from "@/lib/work/workStartQueueStore";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

/** Brings this window forward and opens the row in Work. */
export async function openWorkRow(row: {
	key: string;
	/** Where its backend keeps the person's conversation with it, once there
	 * is one. */
	place?: WorkConversationPlace;
}): Promise<void> {
	if (row.place) return openWorkConversation(row.place);
	await bringWindowForward();
	useWorkNewStore.getState().close();
	useWorkStartQueueStore.getState().clearSelection();
	useWorkConversationStore.getState().select(row.key);
	// As a conversation opens: a folded sidebar stays folded.
	useWindowSidebarStore.getState().setTab("work");
}
