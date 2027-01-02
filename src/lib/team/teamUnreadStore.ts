// The team space's unread counts in this window, for what shows them outside
// the team client's tree: the rail's Channels and Work tabs and the app
// icon's badge.
import { create } from "zustand";
import { subscribeAgentChannels } from "@/lib/team/agentChannels";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { nextCountChange, sameTeamUnread, type TeamUnread, teamUnreadCount } from "@/lib/team/teamUnread";

/** The longest a timer waits; a longer delay overflows and fires at once. */
const LONGEST_TIMER_MS = 2 ** 31 - 1;

const NONE: TeamUnread = { channels: 0, agents: 0, unreadFrom: [] };

export const useTeamUnread = create<TeamUnread>(() => NONE);

/** Keeps `useTeamUnread` on what `store` holds, counted again also when a
 * mute ends, a channel link changes or its agent goes away. */
export function publishTeamUnread(store: TeamClientStore, directs?: Pick<DirectConversations, "subscribe" | "getState">): () => void {
	let muteEnds: ReturnType<typeof setTimeout> | undefined;
	const publish = () => {
		const now = Date.now();
		const state = store.getState();
		const counted = teamUnreadCount(state, now, directs?.getState().rows);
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
	const stopDirects = directs?.subscribe(publish);
	return () => {
		stop();
		stopLinks();
		stopDirects?.();
		clearTimeout(muteEnds);
		useTeamUnread.setState(NONE, true);
	};
}
