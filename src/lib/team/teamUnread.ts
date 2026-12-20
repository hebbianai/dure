// What waits for the person in the team space while they are elsewhere
// (#1631): the unread messages of their direct conversations and the unread
// messages that name them in channels, as far as what they chose for each
// conversation lets those alert them, as alerts do. What their agents told
// them in their personal workspace counts on the rail's Work tab, where it is
// read (#2970); the rest on Channels. The app icon's badge counts both. The
// Channels list shows each row's own unread and mentions, whatever was
// chosen there.
import { alertsByChoice } from "@/lib/team/chatAlerts";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import type { TeamListedConversation } from "@/lib/team/teamModel";

type Counted = Pick<
	TeamListedConversation,
	"conversation" | "unread" | "mentions" | "notifications"
>;

/** What one conversation holds for the person: every unread message of a
 * direct conversation, else the unread ones that name them. */
export function unreadForPerson(listed: Counted, nowMs: number): number {
	const { kind } = listed.conversation;
	if (kind === "dm" && alertsByChoice("direct", listed.notifications, nowMs))
		return listed.unread;
	return alertsByChoice("mention", listed.notifications, nowMs)
		? listed.mentions
		: 0;
}

/** What waits for the person, by where they read it. */
export interface TeamUnread {
	/** In Channels: its channels and the person's conversations with people. */
	channels: number;
	/** In Work: what their agents told them in their personal workspace. */
	agents: number;
}

/** What every joined workspace holds for the person, each message counted
 * once. */
export function teamUnreadCount(state: TeamClientState, nowMs: number): TeamUnread {
	const counted: TeamUnread = { channels: 0, agents: 0 };
	for (const { workspace, listed: conversations } of state.workspaces.values()) {
		for (const listed of conversations.values()) {
			const agents = workspace.personal === true && listed.conversation.kind === "dm";
			counted[agents ? "agents" : "channels"] += unreadForPerson(listed, nowMs);
		}
	}
	return counted;
}

/** When what the person chose next changes what is counted: the soonest
 * end of a mute still running at `nowMs`, if any. */
export function nextCountChange(
	state: TeamClientState,
	nowMs: number,
): number | undefined {
	let next: number | undefined;
	for (const workspace of state.workspaces.values()) {
		for (const { notifications } of workspace.listed.values()) {
			const until = notifications?.mutedUntilMs;
			if (
				until !== undefined &&
				until > nowMs &&
				(next === undefined || until < next)
			)
				next = until;
		}
	}
	return next;
}
