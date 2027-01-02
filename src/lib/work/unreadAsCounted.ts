// Work's rows outside Work's screen (#3098) mark unread as the always-on
// count does: the menu bar item and the quick message box are looked at
// while no window is seen.
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import type { TeamUnread } from "@/lib/team/teamUnread";
import { agentKey, partyAgentId } from "@/lib/work/conversationList";

/** The link names an agent on this computer. A server can have one of
 * the same id, with a different row and no such link. */
export function teammateQuestionsByRow(channels: TeamUnread["teammateQuestions"]) {
	return channels && new Map([...channels.values()].map((id) => [agentKey(LOCAL_BACKEND_PROFILE, id), 1]));
}

/** The person's conversations with the agents on this computer, unread as
 * the always-on count has them (`unreadFrom`, useTeamUnread): the
 * conversations list rests while no window is seen (#2825), and the number
 * beside the icon does not, so the dots follow the number. One with unread
 * words keeps its own count, else counts one; a question still open keeps
 * its mark. Server messages already come from the same rows the number
 * counts (#2997), even when an agent here has the same id. */
export function unreadAsCounted(
	directs: readonly DirectConversation[],
	unreadFrom: readonly string[],
): readonly DirectConversation[] {
	const told = new Set(unreadFrom);
	return directs.map((direct) => {
		const agentId = direct.source.profile === LOCAL_BACKEND_PROFILE ? partyAgentId(direct) : undefined;
		if (agentId === undefined) return direct;
		const unread = told.has(agentId) ? Math.max(direct.unread, 1) : 0;
		return unread === direct.unread ? direct : { ...direct, unread };
	});
}
