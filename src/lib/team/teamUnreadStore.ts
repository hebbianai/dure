// The team space's unread counts in this window, for what shows them outside
// the team client's tree: the rail's Channels and Work tabs and the app
// icon's badge.
import { create } from "zustand";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { nextCountChange, type TeamUnread, teamUnreadCount } from "@/lib/team/teamUnread";

/** The longest a timer waits; a longer delay overflows and fires at once. */
const LONGEST_TIMER_MS = 2 ** 31 - 1;

const NONE: TeamUnread = { channels: 0, agents: 0, unreadFrom: [] };

export const useTeamUnread = create<TeamUnread>(() => NONE);

/** Keeps `useTeamUnread` on what `store` holds, counted again also when a
 * mute ends, until the returned stop, which leaves nothing counted. */
export function publishTeamUnread(store: TeamClientStore): () => void {
	let muteEnds: ReturnType<typeof setTimeout> | undefined;
	const publish = () => {
		const now = Date.now();
		const state = store.getState();
		const counted = teamUnreadCount(state, now);
		const held = useTeamUnread.getState();
		if (
			held.channels !== counted.channels ||
			held.agents !== counted.agents ||
			held.unreadFrom.join("\n") !== counted.unreadFrom.join("\n")
		)
			useTeamUnread.setState(counted);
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
		useTeamUnread.setState(NONE);
	};
}
