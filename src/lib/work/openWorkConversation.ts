// Shows the person's conversation with an agent in this window's Work, as a
// click on the agent's alert asks (#3105): Work as the main view, on that
// conversation, which reads it as opening it does (#2996).
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	useWorkConversationStore,
	type WorkConversationPlace,
} from "@/lib/work/workConversationStore";

export function openWorkConversation(place: WorkConversationPlace): void {
	useWorkConversationStore.getState().open(place);
	useWindowSidebarStore.getState().setTab("work");
}
