// Opens the person's conversation with an agent in this window's Work view.
// A click on the agent's alert (#3105) and the menu bar (#3098) open it so.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	useWorkConversationStore,
	type WorkConversationPlace,
} from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

/** By where its backend keeps it, so one not listed yet, such as one an
 * agent's first message just made, opens once Work lists it. */
export async function openWorkConversation({
	organization,
	conversation,
}: WorkConversationPlace): Promise<void> {
	await bringWindowForward();
	useWorkNewStore.getState().close();
	useWorkConversationStore.getState().open({ organization, conversation });
	useWindowSidebarStore.getState().setTab("work");
}
