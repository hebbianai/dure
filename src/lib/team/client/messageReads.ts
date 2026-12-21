// Bounded message-page reads, shared by opening, refreshing and paging a
// conversation. The store still applies each answer with its watch events.
import type { TeamAnswer, TeamRange, TeamRefused } from "@/lib/team/client/contract";
import type { AskHost } from "@/lib/team/client/reads";
import type { ConversationId, OrganizationId } from "@/lib/team/teamModel";

type Read = (...args: Parameters<AskHost>) => Promise<TeamAnswer | TeamRefused>;
const PAGE = 50;

export function createMessageReads(read: Read) {
	const timeline = (organization: OrganizationId, conversation: ConversationId, range: TeamRange = "latest") =>
		read(
			organization,
			{ read: "timeline", conversation, range, limit: PAGE },
			{ read: "timeline", conversation, range },
		);
	const thread = (organization: OrganizationId, conversation: ConversationId, root: number) =>
		read(
			organization,
			{ read: "thread", conversation, root, range: "latest", limit: PAGE },
			{ read: "thread", conversation, root, range: "latest" },
		);
	return {
		timeline,
		thread,
		/** One displayed page, without rereading the workspace or its members. */
		refresh(organization: OrganizationId, conversation: ConversationId, root?: number) {
			return root === undefined ? timeline(organization, conversation) : thread(organization, conversation, root);
		},
	};
}
