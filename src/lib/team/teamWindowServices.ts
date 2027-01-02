// What runs over a window's team client store besides the Channels view:
// chat alerts, read marks shared with the other windows, and the unread
// count the rail and the app badge show.
import { installChatAlerts } from "@/lib/team/chatAlertService";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { shareReadMarks } from "@/lib/team/readMarkSharing";
import { publishTeamUnread } from "@/lib/team/teamUnreadStore";

export function attachTeamWindowServices(
	store: TeamClientStore,
	client: TeamClient,
): () => void {
	const stops = [
		installChatAlerts(store, client),
		shareReadMarks(store),
		publishTeamUnread(store, directConversations()),
	];
	return () => {
		for (const stop of stops) stop();
	};
}
