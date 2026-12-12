// What waits for the person in the team space while they are elsewhere
// (#1631): the unread messages of their direct conversations and the unread
// messages that name them in channels, as far as what they chose for each
// conversation lets those alert them. The Channels tab on the rail and the
// app icon's badge count it; the Channels list shows the same per row.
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

/** What every joined workspace holds for the person. */
export function teamUnreadCount(state: TeamClientState, nowMs: number): number {
	let count = 0;
	for (const workspace of state.workspaces.values()) {
		for (const listed of workspace.listed.values())
			count += unreadForPerson(listed, nowMs);
	}
	return count;
}
