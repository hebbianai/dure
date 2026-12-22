// The team space's unread counts in this window, for what shows them outside
// the team client's tree: the rail's Channels and Work tabs and the app
// icon's badge.
import { create } from "zustand";
import type { TeamClientStore } from "@/lib/team/client/teamClientStore";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import {
	nextCountChange,
	type ServerAgentUnread,
	serverUnreadCount,
	type TeamUnread,
	teamUnreadCount,
} from "@/lib/team/teamUnread";

/** The longest a timer waits; a longer delay overflows and fires at once. */
const LONGEST_TIMER_MS = 2 ** 31 - 1;

type TeamUnreadState = TeamUnread & ServerAgentUnread;

const NONE_LOCAL: Pick<TeamUnreadState, "channels" | "agents" | "unreadFrom"> = {
	channels: 0,
	agents: 0,
	unreadFrom: [],
};
const NONE_SERVERS: ServerAgentUnread = {
	serverAgents: 0,
	serverUnreadFrom: [],
};
const NONE: TeamUnreadState = { ...NONE_LOCAL, ...NONE_SERVERS };

const sameIds = (left: readonly string[], right: readonly string[]) =>
	left.length === right.length && left.every((id, index) => id === right[index]);

export const useTeamUnread = create<TeamUnreadState>(() => NONE);

/** Keeps `useTeamUnread` on what `store` holds, counted again also when a
 * mute ends, until the returned stop, which leaves nothing of that store
 * counted. */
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
			!sameIds(held.unreadFrom, counted.unreadFrom)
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
		useTeamUnread.setState(NONE_LOCAL);
	};
}

/** Keeps `useTeamUnread`'s server counts on what `list` holds, until the
 * returned stop, which leaves nothing of servers counted (#2997). */
export function publishServerUnread(
	list: Pick<DirectConversations, "getState" | "subscribe">,
): () => void {
	const publish = () => {
		const counted = serverUnreadCount(list.getState().rows);
		const held = useTeamUnread.getState();
		if (
			held.serverAgents !== counted.serverAgents ||
			!sameIds(held.serverUnreadFrom, counted.serverUnreadFrom)
		)
			useTeamUnread.setState(counted);
	};
	publish();
	const stop = list.subscribe(publish);
	return () => {
		stop();
		useTeamUnread.setState(NONE_SERVERS);
	};
}
