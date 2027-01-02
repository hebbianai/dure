import { useShallow } from "zustand/react/shallow";
import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { keptByPlace } from "@/lib/agents/agentHostReferences";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentChannel, type AgentChannel } from "@/lib/team/agentChannels";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { ownedAgentWorkspace } from "@/lib/team/flows/workspaceFlows";
import type { TeamFlowsSnapshot } from "@/lib/team/flows/flowsModel";
import { conversationKey, isSentSecret, type TeamChannelsSnapshot, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";
import type { AnswerProject } from "@/lib/work/cloudPlace";
import { useStore } from "@/store";
import type { Agent, Project } from "@/types";

/** The project whose rules an answer of this computer's agent is checked by,
 * from the app's own records, named by its path as a local start names it.
 * Undefined when they don't tell: none, more than one, or one on a server. */
function answerProjectFor(
	agentId: string, { agents, projects }: { agents: readonly Agent[]; projects: readonly Project[] },
): AnswerProject | undefined {
	const target = resolveBackendAgentTarget(agents, projects, agentId, LOCAL_BACKEND_PROFILE);
	if (target.kind !== "match") return;
	const [project, another] = projects.filter(({ id }) => id === target.agent.projectId);
	if (!project) return keptByPlace(target.agent) ? { kind: "kept_by_place", agentId } : undefined;
	return project.kind === "local" && !another ? { kind: "folder", path: project.path } : undefined;
}

export function useAnswerProject(agentId: string) {
	return useStore(useShallow((state) => answerProjectFor(agentId, state)));
}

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
	if (!owner || !guest) return;
	// An admission may succeed even when the channel grant failed. The
	// owner can still revoke that membership, but cannot exchange messages.
	if (listed?.conversation.kind !== "channel" ||
		listed.conversation.visibility !== "private" || listed.placeNotice ||
		listed.conversation.name !== channel.agentName || !listed.granted.includes("thread.reply") || team.moreMembers?.has(key) ||
		members?.length !== 2 || !members.includes(owner.principal) || !members.includes(guest.principal)) return { guest };
	return { guest, ready: { key, owner, guest, lastSeq: listed.conversation.lastSeq, unread: listed.unread } };
}

export type QuestionPair = Extract<ReturnType<typeof questionPair>, { ready: object }>["ready"];

type Reader = Pick<TeamClient, "query">;
export interface IncomingQuestion {
	question: TeamMessage;
	root: TeamMessage;
}

async function readFrom(client: Reader, channel: AgentChannel, after: number, limit: number, root?: number) {
	const range = { conversation: channel.conversation, range: { after }, limit };
	const page = await client.query(channel.organization, root === undefined
		? { read: "messages", ...range }
		: { read: "thread", root, ...range });
	if ("refused" in page || page.answer !== "messages" || page.checked?.memoryBroken ||
		page.checked?.membershipConflict || page.checked?.placeConflicts?.length) return;
	return page;
}

/** Read roots and replies in one order, starting at the owner's last
 * decision. A recent page alone could skip both a backlog and old threads. */
export async function nextTeammateQuestion(
	client: Reader, channel: AgentChannel, guest: string, lastSeq: number,
): Promise<IncomingQuestion | null | undefined> {
	let after = channel.through ?? 0;
	while (after < lastSeq) {
		const page = await readFrom(client, channel, after, 50);
		if (!page || page.missing !== undefined || page.checked?.dropped) return;
		for (const question of page.messages) {
			if (question.seq <= after || question.author !== guest || question.shownAs !== "signed" ||
				question.deletedAtMs !== undefined || !question.body.trim()) continue;
			if (question.threadRoot === undefined) return { question, root: question };
			const root = (await readFrom(client, channel, question.threadRoot - 1, 1))?.messages[0];
			if (!root || root.seq !== question.threadRoot || root.threadRoot !== undefined ||
				root.conversation !== channel.conversation) return;
			// A reply to a withdrawn root can no longer be answered there.
			if (root.shownAs === "removed" || root.deletedAtMs !== undefined) continue;
			if (root.shownAs !== "signed") return;
			return { question, root };
		}
		const end = page.messages[page.messages.length - 1]?.seq;
		if (!page.more) return null;
		if (!end || end <= after) return;
		after = end;
	}
	return null;
}

/** Match the backend's automatic_reply_to in personal/replies.rs. Only
 * these turn completions identify the last input the agent took in. */
function answeredThrough(message: TeamMessage) {
	const seq = /^reply-[0-9a-f]{64}-(\d+)$/i.exec(message.clientId)?.[1];
	return seq && Number(seq) < message.seq ? Number(seq) : undefined;
}

interface AnswerReview {
	asked: boolean;
	answer?: string;
	combined?: boolean;
	posts?: TeamMessage[];
}

export function proposedAnswer(
	messages: readonly TeamMessage[], viewer: string, agent: string, postId: string,
): AnswerReview {
	const at = messages.findIndex((entry) => entry.author === viewer && entry.clientId === postId);
	if (at < 0) return { asked: false };
	const prompt = messages[at];
	if (prompt.deletedAtMs !== undefined || prompt.editedAtMs !== undefined || prompt.notDelivered?.length)
		return { asked: true };
	const posts: TeamMessage[] = [];
	let previous = 0;
	for (const message of messages) {
		if (message.author !== agent || message.shownAs !== "agent" || message.threadRoot !== undefined) continue;
		const through = answeredThrough(message);
		if (message.seq <= prompt.seq || (through !== undefined && through < prompt.seq)) {
			previous = Math.max(previous, through ?? message.seq - 1);
			continue;
		}
		// Like the host, stop at the first turn that could have answered
		// this input. A notice can itself complete a turn. Don't move on
		// to an unrelated turn even if the first answer can't be shared.
		if (message.ask || message.answers?.value || isSentSecret(message) || message.deletedAtMs !== undefined ||
			message.replacedBy !== undefined || !message.body.trim()) break;
		if (through === undefined) {
			if (message.clientId.startsWith("reply-")) break;
			posts.push(message);
			continue;
		}
		if (posts.length) break;
		const combined = messages.some((entry) => entry.author === viewer && entry.seq !== prompt.seq &&
			entry.seq > previous && entry.seq <= through);
		return { asked: true, combined, answer: message.body };
	}
	return { asked: true, posts };
}

function matches(now: TeamMessage, seen: TeamMessage) {
	return now.conversation === seen.conversation && now.threadRoot === seen.threadRoot && now.seq === seen.seq &&
		now.author === seen.author && now.clientId === seen.clientId && now.editedAtMs === seen.editedAtMs &&
		now.body === seen.body && now.deletedAtMs === undefined;
}

export function stillLinked(channel: AgentChannel, seq: number) {
	const link = agentChannel(channel.organization);
	return link && link.agentId === channel.agentId && link.conversation === channel.conversation &&
		link.agentName === channel.agentName && (link.through ?? 0) < seq;
}

/** Check the signed text and current audience again on each press. */
export async function confirmTeammateQuestion(
	client: Reader, channel: AgentChannel, owner: string, seen: IncomingQuestion,
): Promise<TeamOutcome> {
	const { organization, conversation } = channel;
	const { question } = seen;
	const changed = { taken: false, notice: { reason: "unknown_message" } } as const;
	const audience = await client.query(organization, { read: "channel_members", conversation, limit: 3 });
	if ("refused" in audience) return { taken: false, notice: audience.refused };
	if (audience.answer !== "channel_members" || audience.next || audience.members.length !== 2 ||
		!audience.members.includes(owner) || !audience.members.includes(question.author)) return changed;
	const now = await nextTeammateQuestion(client, channel, question.author, question.seq);
	if (!now || !matches(now.question, question) || !matches(now.root, seen.root) ||
		!stillLinked(channel, question.seq)) return changed;
	return { taken: true };
}

/** A host can acknowledge a retry by id alone. The signed copy in the
 * original thread tells us what the guest actually got. */
export async function readPostedAnswer(
	client: Reader, channel: AgentChannel, question: TeamMessage, owner: string, clientId: string,
): Promise<TeamMessage | undefined> {
	const root = question.threadRoot ?? question.seq;
	let after = question.seq;
	for (;;) {
		const page = await readFrom(client, channel, after, 50, root);
		if (!page) return;
		const match = page.messages.find((message) => message.shownAs === "signed" && message.author === owner &&
			message.clientId === clientId && message.threadRoot === root && message.conversation === channel.conversation);
		if (match) return match;
		const end = page.messages[page.messages.length - 1]?.seq;
		if (!page.more || !end || end <= after) return;
		after = end;
	}
}
