// The team space's unread count in this window, for what shows it outside
// the team client's tree: the rail's Channels tab and the app icon's badge.
import { create } from "zustand";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { teamUnreadCount } from "@/lib/team/teamUnread";

export const useTeamUnread = create<{ count: number }>(() => ({ count: 0 }));

/** Keeps `useTeamUnread` on what `store` holds until the returned stop,
 * which leaves nothing counted. */
export function publishTeamUnread(store: TeamClientStore): () => void {
	const publish = () => {
		const count = teamUnreadCount(store.getState(), Date.now());
		if (useTeamUnread.getState().count !== count)
			useTeamUnread.setState({ count });
	};
	publish();
	const stop = store.subscribe(publish);
	return () => {
		stop();
		useTeamUnread.setState({ count: 0 });
	};
}
