// Shows a team message in this window, as a click on its alert asks
// (#1631): Channels as the main view, on the message's conversation, with
// the thread open when it is a reply.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { ChatMessagePlace } from "@/lib/team/chatAlerts";

export function openTeamConversation(place: ChatMessagePlace): void {
	useWindowSidebarStore.getState().setTab("channels");
	const view = useChannelsView.getState();
	view.selectConversation(place.organization, place.conversation);
	if (place.thread !== undefined)
		view.openPanel({ kind: "thread", root: place.thread });
}
