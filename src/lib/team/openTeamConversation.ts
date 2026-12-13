// Shows a team message in this window, as a click on its alert asks
// (#1631): Channels as the main view, on the message's conversation, with
// the thread open when it is a reply.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { ChatMessagePlace } from "@/lib/team/chatAlerts";
import {
	type ConversationKey,
	conversationKey,
	type OrganizationId,
} from "@/lib/team/teamModel";

export function openTeamConversation(place: ChatMessagePlace): void {
	useWindowSidebarStore.getState().setTab("channels");
	const key = conversationKey(place.organization, place.conversation);
	useChannelsView.getState().selectConversation(key);
	if (place.thread !== undefined)
		openThreadOnceShown(place.organization, key, place.thread);
}

/** Opens a thread beside its conversation once the view shows that: one
 * chosen before it is listed, as in a window that opens for the click,
 * shows when it is. Another choice, or the end of the view's wait, opens
 * nothing. */
function openThreadOnceShown(
	organization: OrganizationId,
	conversation: ConversationKey,
	root: number,
): void {
	const { choices } = useChannelsView.getState();
	const shown = (state: ReturnType<typeof useChannelsView.getState>) =>
		state.shown === organization &&
		state.conversations.get(organization) === conversation;
	const open = () =>
		useChannelsView
			.getState()
			.openPanel({ kind: "thread", conversation, root });
	if (shown(useChannelsView.getState())) {
		open();
		return;
	}
	const stop = useChannelsView.subscribe((state) => {
		if (shown(state)) {
			stop();
			open();
		} else if (state.choices !== choices || state.awaited === null) stop();
	});
}
