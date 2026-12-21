// Opens one of Work's rows from outside Work's screen (#3098): the menu bar
// item's rows, and the quick message box's agents whose own box only Work
// shows.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import { workPreviewOn } from "@/lib/work/workPreview";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

/** Brings this window forward and opens the row in Work, or its
 * conversation in Channels while Work shows the old screen. */
export async function openWorkRow(row: {
	key: string;
	/** Where its backend keeps the person's conversation with it, once there
	 * is one. */
	place?: WorkConversationPlace;
	/** The app's agent, when the app runs it. */
	agentId?: string;
}): Promise<void> {
	if (row.place) return openWorkConversation(row.place);
	await bringWindowForward();
	if (workPreviewOn()) useWorkConversationStore.getState().select(row.key);
	else if (row.agentId !== undefined) useWorkViewStore.getState().select(row.agentId);
	// As a conversation opens: a folded sidebar stays folded.
	useWindowSidebarStore.getState().setTab("work");
}
