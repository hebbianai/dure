// What runs over a window's team client store besides the Channels view:
// chat alerts, and the unread count the rail and the app badge show.
import { installChatAlerts } from "@/lib/team/chatAlertService";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { publishTeamUnread } from "@/lib/team/teamUnreadStore";

export function attachTeamWindowServices(store: TeamClientStore): () => void {
	const stops = [installChatAlerts(store), publishTeamUnread(store)];
	return () => {
		for (const stop of stops) stop();
	};
}
