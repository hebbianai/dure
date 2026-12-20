// The team space's unread count in this window, for what shows it outside
// the team client's tree: the rail's Channels tab and the app icon's badge.
import { create } from "zustand";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { nextCountChange, teamUnreadCount } from "@/lib/team/teamUnread";

/** The longest a timer waits; a longer delay overflows and fires at once. */
const LONGEST_TIMER_MS = 2 ** 31 - 1;

export const useTeamUnread = create<{ count: number }>(() => ({ count: 0 }));

/** Keeps `useTeamUnread` on what `store` holds, counted again also when a
 * mute ends, until the returned stop, which leaves nothing counted. */
export function publishTeamUnread(store: TeamClientStore): () => void {
	let muteEnds: ReturnType<typeof setTimeout> | undefined;
	const publish = () => {
		const now = Date.now();
		const state = store.getState();
		const count = teamUnreadCount(state, now);
		if (useTeamUnread.getState().count !== count)
			useTeamUnread.setState({ count });
		clearTimeout(muteEnds);
		const next = nextCountChange(state, now);
		muteEnds =
			next === undefined
				? undefined
				: setTimeout(publish, Math.min(next - now, LONGEST_TIMER_MS));
	};
	publish();
	const stop = store.subscribe(publish);
	return () => {
		stop();
		clearTimeout(muteEnds);
		useTeamUnread.setState({ count: 0 });
	};
}
