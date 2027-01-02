// What waits for the person in the team space while they are elsewhere
// (#1631): the unread messages of their direct conversations and the unread
// messages that name them in channels, as far as what they chose for each
// conversation lets those alert them, as alerts do. What their agents told
// them in their personal workspace counts on the rail's Work tab, where it is
// read (#2970); the rest on Channels. The app icon's badge counts both. An
// agent that waits for the person and whose words wait unread counts once,
// as unread. An agent of whom nobody knows whether it has the person's
// message (#4301) waits in Work's list unless it is stopped, and counts once
// with those. The Channels list shows each row's own unread and mentions,
// whatever was chosen there.
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { alertsByChoice, linkedQuestionChannel } from "@/lib/team/chatAlerts";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { recentAgent } from "@/lib/team/recentConversations";
import { conversationKey, type ConversationKey, type TeamListedConversation } from "@/lib/team/teamModel";

type Counted = Pick<
	TeamListedConversation,
	"conversation" | "unread" | "mentions" | "notifications"
>;

/** What one conversation holds for the person: every unread message of a
 * direct conversation or question channel, else the unread ones that name them. */
export function unreadForPerson(listed: Counted, nowMs: number, questionChannel = false): number {
	const { kind } = listed.conversation;
	if ((kind === "dm" || questionChannel) && alertsByChoice("direct", listed.notifications, nowMs))
		return listed.unread;
	return alertsByChoice("mention", listed.notifications, nowMs)
		? listed.mentions
		: 0;
}

type PersonalUnread = { unread: number; lastSeq: number; agentId?: string };

/** What waits for the person, by where they read it. */
export interface TeamUnread {
	/** In Channels: its channels and the person's conversations with people. */
	channels: number;
	/** In Work: personal messages and questions for the person's agents. */
	agents: number;
	/** Channels awaiting review and the local agent where each opens. */
	teammateQuestions?: ReadonlyMap<ConversationKey, string>;
	/** Agent ids for the needs-person count. The team store names local
	 * agents only. Work matches senders to app agents by backend first. */
	unreadFrom: readonly string[];
	/** Of whom nobody knows whether they have the person's message (#4301),
	 * and who aren't stopped: an agent the app lists by the same id, any
	 * other by its conversation. Their rows wait in Work's list, so its count
	 * names them (`readWorkUnread`); the team store alone can't say. */
	unconfirmedFrom?: readonly string[];
	/** Work needs the last message even for conversations outside its
	 * recent page, and even when a read leaves the unread total unchanged. */
	personal?: ReadonlyMap<ConversationKey, PersonalUnread>;
}

/** What every joined workspace holds for the person. A linked channel's
 * read mark is independent of what the owner has answered or dismissed.
 * Its sequence includes the owner's replies, so it can signal a wait but
 * cannot tell how many questions there are. */
export function teamUnreadCount(state: TeamClientState, nowMs: number, rows: readonly DirectConversation[] = []): TeamUnread {
	let channels = 0;
	let agents = 0;
	const unreadFrom = new Set<string>();
	const personal = new Map<ConversationKey, PersonalUnread>();
	const teammateQuestions = new Map<ConversationKey, string>();
	for (const held of state.workspaces.values()) {
		const { workspace, listed: conversations, people } = held;
		const link = linkedQuestionChannel(held);
		for (const listed of conversations.values()) {
			if (workspace.personal === true && listed.conversation.kind !== "dm") continue;
			const questions = link?.conversation === listed.conversation.id;
			// After removal the same questions still alert, but the person
			// reads them in Channels. A missing page isn't a removal.
			const unread = unreadForPerson(listed, nowMs, questions);
			if (questions && !rows.some((row) => {
				const agent = recentAgent(row);
				return row.source.profile === LOCAL_BACKEND_PROFILE && agent?.here === false && agent.agentId === link.agentId;
			})) {
				if (listed.conversation.lastSeq > (link.through ?? 0) &&
					(alertsByChoice("direct", listed.notifications, nowMs) || unread > 0)) {
					unreadFrom.add(link.agentId);
					teammateQuestions.set(conversationKey(workspace.id, link.conversation), link.agentId);
				}
				continue;
			}
			if (unread === 0) continue;
			if (workspace.personal !== true) {
				channels += unread;
				continue;
			}
			agents += unread;
			let agentId: string | undefined;
			for (const party of listed.conversation.parties ?? []) {
				const principal = people.get(party);
				if (principal?.kind === "agent" && principal.agentId !== undefined) {
					agentId = principal.agentId;
					unreadFrom.add(agentId);
				}
			}
			personal.set(conversationKey(workspace.id, listed.conversation.id), {
				unread, lastSeq: listed.conversation.lastSeq, agentId,
			});
		}
	}
	return {
		channels, agents: agents + new Set(teammateQuestions.values()).size, unreadFrom: [...unreadFrom].sort(),
		...(personal.size && { personal }),
		...(teammateQuestions.size && { teammateQuestions }),
	};
}

/** Whether two counts say the same, for whoever keeps the older object. */
export function sameTeamUnread(one: TeamUnread, other: TeamUnread): boolean {
	if (one.teammateQuestions?.size !== other.teammateQuestions?.size) return false;
	for (const [key, agentId] of one.teammateQuestions ?? []) {
		if (agentId !== other.teammateQuestions?.get(key)) return false;
	}
	if (one.personal?.size !== other.personal?.size) return false;
	for (const [key, entry] of one.personal ?? []) {
		const next = other.personal?.get(key);
		if (entry.unread !== next?.unread || entry.lastSeq !== next.lastSeq || entry.agentId !== next.agentId) return false;
	}
	return (
		one.channels === other.channels &&
		one.agents === other.agents &&
		one.unreadFrom.join("\n") === other.unreadFrom.join("\n") &&
		(one.unconfirmedFrom ?? []).join("\n") === (other.unconfirmedFrom ?? []).join("\n")
	);
}

/** How many agents wait for the person with nothing unread from them: those
 * in `needsYou`, and those of whom nobody knows whether they have the
 * person's message (#4301), each once. One whose words wait unread counts
 * once, as unread (#2970). */
export function needYouOnly(needsYou: Iterable<string>, unread: TeamUnread): number {
	const told = new Set(unread.unreadFrom);
	const needing = new Set<string>();
	let count = 0;
	for (const agentId of needsYou) {
		needing.add(agentId);
		if (!told.has(agentId)) count += 1;
	}
	for (const agentId of unread.unconfirmedFrom ?? []) if (!told.has(agentId) && !needing.has(agentId)) count += 1;
	return count;
}

/** When what the person chose next changes what is counted: the soonest
 * end of a mute still running at `nowMs`, if any. */
export function nextCountChange(
	state: TeamClientState,
	nowMs: number,
): number | undefined {
	let next: number | undefined;
	for (const { workspace, listed } of state.workspaces.values()) {
		for (const { conversation, notifications } of listed.values()) {
			if (workspace.personal === true && conversation.kind !== "dm") continue;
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
