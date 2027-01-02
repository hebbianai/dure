import { agentChannel, type AgentChannel } from "@/lib/team/agentChannels";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { ownedAgentWorkspace } from "@/lib/team/flows/workspaceFlows";
import type { TeamFlowsSnapshot } from "@/lib/team/flows/flowsModel";
import { conversationKey, isSentSecret, type TeamChannelsSnapshot, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";

/** The signed-in person must be the only owner and this guest the only
 * other member, both in the private channel. Personal and remote workspaces
 * are never destinations, even if they use the same conversation id. */
export function questionPair(
	channel: AgentChannel, flows: TeamFlowsSnapshot, team: TeamChannelsSnapshot,
) {
	const { organization, conversation } = channel;
	const workspace = ownedAgentWorkspace(flows, team, organization);
	if (workspace?.members.length !== 2) return;
	const owner = workspace.members.find((person) => person.you && person.role === "owner");
	const guest = workspace.members.find((person) => !person.you && person.role === "member");
	const key = conversationKey(organization, conversation);
	const listed = team.conversations.get(organization)?.find((entry) => entry.key === key);
	const members = team.members.get(key);
	if (!owner || !guest || !listed || listed.conversation.kind !== "channel" ||
		listed.conversation.visibility !== "private" || listed.placeNotice ||
		listed.conversation.name !== channel.agentName || !listed.granted.includes("thread.reply") || team.moreMembers?.has(key) ||
		members?.length !== 2 || !members.includes(owner.principal) || !members.includes(guest.principal)) return;
	return { key, owner, guest };
}

export function nextTeammateQuestion(messages: readonly TeamMessage[], guest: string, through = 0) {
	return messages.find((message) => message.seq > through && message.author === guest &&
		message.shownAs === "signed" && message.threadRoot === undefined &&
		message.deletedAtMs === undefined && !!message.body.trim());
}

/** Use the host's normal post idempotency, including across windows. A
 * revised question gets a new review. No personal agent id leaves Work. */
export function questionPostId(channel: AgentChannel, question: TeamMessage) {
	return `question-${channel.organization}-${question.seq}-${question.editedAtMs ?? 0}`;
}

/** Only propose a draft from the addressed agent after this exact post.
 * A different owner message or an agent's request ends the inference. */
export function proposedAnswer(messages: readonly TeamMessage[], viewer: string, agent: string, postId: string) {
	const at = messages.findIndex((entry) => entry.author === viewer && entry.clientId === postId);
	if (at < 0) return { asked: false };
	const prompt = messages[at];
	const reply = messages[at + 1];
	if (prompt.deletedAtMs !== undefined || prompt.editedAtMs !== undefined || prompt.notDelivered?.length ||
		reply?.author !== agent || reply.shownAs !== "agent" || reply.deletedAtMs !== undefined ||
		reply.ask || isSentSecret(reply) || reply.answers?.value || reply.replacedBy !== undefined ||
		(reply.answers && reply.answers.seq !== prompt.seq) || !reply.body.trim()) return { asked: true };
	return { asked: true, answer: reply.body };
}

/** Check the signed text and current audience again on each press. A stale
 * panel, an offline device or a changed root cannot authorize a post. */
export async function confirmTeammateQuestion(
	client: Pick<TeamClient, "query">, channel: AgentChannel, owner: string, question: TeamMessage,
): Promise<TeamOutcome> {
	const { organization, conversation } = channel;
	const changed = { taken: false, notice: { reason: "unknown_message" } } as const;
	const audience = await client.query(organization, { read: "channel_members", conversation, limit: 3 });
	if ("refused" in audience) return { taken: false, notice: audience.refused };
	if (audience.answer !== "channel_members" || audience.next || audience.members.length !== 2 ||
		!audience.members.includes(owner) || !audience.members.includes(question.author)) return changed;
	const page = await client.query(organization, {
		read: "timeline", conversation, range: { after: question.seq - 1 }, limit: 1,
	});
	if ("refused" in page) return { taken: false, notice: page.refused };
	if (page.answer !== "messages" || page.checked?.memoryBroken || page.checked?.membershipConflict ||
		page.checked?.placeConflicts?.length) return changed;
	const now = page.messages[0];
	const link = agentChannel(organization);
	if (!link || link.agentId !== channel.agentId || link.conversation !== conversation ||
		link.agentName !== channel.agentName || (link.through ?? 0) >= question.seq ||
		now?.shownAs !== "signed" || now.conversation !== conversation || now.threadRoot !== undefined ||
		now.seq !== question.seq || now.author !== question.author || now.clientId !== question.clientId ||
		now.editedAtMs !== question.editedAtMs || now.body !== question.body || now.deletedAtMs !== undefined) return changed;
	return { taken: true };
}
