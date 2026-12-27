// The person's first words to an agent that has not written to them
// (#3111): the first send opens their direct conversation on the backend
// that runs the agent, by the agent's id there, and says the words in it.
// The conversation then stands where the box was, whatever the agent's
// provider.
import { sendPostFiles } from "@/lib/team/client/channelsSource";
import type { DirectConversations } from "@/lib/team/direct/directConversations";
import type { TeamDraftFile, TeamNotice } from "@/lib/team/teamModel";

/** What one first send came to. A conversation is listed once a message is
 * in it, so after a refusal nothing but this box says why. */
export type WriteFirstOutcome = { taken: true } | { taken: false; notice: TeamNotice };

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
	files: readonly TeamDraftFile[] = [],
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
	try {
		const attachments = await sendPostFiles(there.files, opened.conversation, files, clientId);
		if ("refused" in attachments) return { taken: false, notice: attachments.refused };
		const reply = await there.client.command(there.organization, {
			do: "post",
			conversation: opened.conversation,
			body,
			mentions: [],
			...(attachments.length ? { attachments } : {}),
			clientId,
		});
		return "refused" in reply ? { taken: false, notice: reply.refused } : { taken: true };
	} catch {
		return { taken: false, notice: UNAVAILABLE };
	}
}
