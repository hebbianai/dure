// The team space's unread counts in this window, for what shows them outside
// the team client's tree: the rail's Channels and Work tabs and the app
// icon's badge.
import { create } from "zustand";
import { subscribeAgentChannels } from "@/lib/team/agentChannels";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import { nextCountChange, sameTeamUnread, type TeamUnread, teamUnreadCount } from "@/lib/team/teamUnread";

/** The longest a timer waits; a longer delay overflows and fires at once. */
const LONGEST_TIMER_MS = 2 ** 31 - 1;

const NONE: TeamUnread = { channels: 0, agents: 0, unreadFrom: [] };

export const useTeamUnread = create<TeamUnread>(() => NONE);

/** Keeps `useTeamUnread` on what `store` holds, counted again also when a
 * mute ends or a channel link changes, until the returned stop. */
export function publishTeamUnread(store: TeamClientStore): () => void {
	let muteEnds: ReturnType<typeof setTimeout> | undefined;
	const publish = () => {
		const now = Date.now();
		const state = store.getState();
		const counted = teamUnreadCount(state, now);
		if (!sameTeamUnread(useTeamUnread.getState(), counted)) useTeamUnread.setState(counted, true);
		clearTimeout(muteEnds);
		const next = nextCountChange(state, now);
		muteEnds =
			next === undefined
				? undefined
				: setTimeout(publish, Math.min(next - now, LONGEST_TIMER_MS));
	};
	publish();
	const stop = store.subscribe(publish);
	const stopLinks = subscribeAgentChannels(publish);
	return () => {
		stop();
		stopLinks();
		clearTimeout(muteEnds);
		useTeamUnread.setState(NONE, true);
	};
}
