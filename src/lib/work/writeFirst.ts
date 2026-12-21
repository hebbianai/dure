// The person's first words to an agent that has not written to them
// (#3111): the first send opens their direct conversation on the backend
// that runs the agent, by the agent's id there, and says the words in it.
// The conversation then stands where the box was, whatever the agent's
// provider.
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import { conversationKey, type ConversationKey, type TeamNotice } from "@/lib/team/teamModel";

/** What one first send came to. A refusal after the conversation opened
 * names it: the words belong in its box from then on. */
export type WriteFirstOutcome =
	| { taken: true; conversation: ConversationKey }
	| { taken: false; notice: TeamNotice; conversation?: ConversationKey };

/** Why nothing was sent when the backend could not be asked. */
const UNAVAILABLE: TeamNotice = { reason: "unavailable" };

/** Opens the person's conversation with `agentId` on the backend `profile`
 * and posts `body` there. Asked again, the backend answers the same
 * conversation, so a second try opens nothing new. */
export async function writeFirst(
	list: Pick<DirectConversations, "openWith" | "workspaceOf">,
	to: { profile: string; agentId: string },
	body: string,
	clientId: string = crypto.randomUUID(),
): Promise<WriteFirstOutcome> {
	let opened: Awaited<ReturnType<DirectConversations["openWith"]>>;
	try {
		opened = await list.openWith(to.profile, to.agentId);
	} catch {
		return { taken: false, notice: UNAVAILABLE };
	}
	if ("refused" in opened) return { taken: false, notice: opened.refused };
	// The backend made its workspace with this conversation, if it had none.
	const there = list.workspaceOf(to.profile);
	if (!there) return { taken: false, notice: UNAVAILABLE };
	const conversation = conversationKey(there.organization, opened.conversation);
	try {
		const reply = await there.client.command(there.organization, {
			do: "post",
			conversation: opened.conversation,
			body,
			mentions: [],
			clientId,
		});
		return "refused" in reply ? { taken: false, notice: reply.refused, conversation } : { taken: true, conversation };
	} catch {
		return { taken: false, notice: UNAVAILABLE, conversation };
	}
}
