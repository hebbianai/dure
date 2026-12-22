// What waits for the person in the team space while they are elsewhere
// (#1631): the unread messages of their direct conversations and the unread
// messages that name them in channels, as far as what they chose for each
// conversation lets those alert them, as alerts do. What their agents told
// them in their personal workspace counts on the rail's Work tab, where it is
// read (#2970); the rest on Channels. The app icon's badge counts both. An
// agent that waits for the person and whose words wait unread counts once,
// as unread. The
// Channels list shows each row's own unread and mentions, whatever was
// chosen there.
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { alertsByChoice } from "@/lib/team/chatAlerts";
import type { TeamClientState } from "@/lib/team/client/teamClientStore";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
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
	/** In Work: what their agents told them in their personal workspace on
	 * this computer. */
	agents: number;
	/** The agents whose words those are, by their id on this computer's
	 * backend, sorted. */
	unreadFrom: readonly string[];
	/** In Work: what their agents on servers told them (#2997). */
	serverAgents?: number;
	/** The server agents whose words those are, by their id on their backend,
	 * sorted. Kept separate from `unreadFrom` so local rows are never marked
	 * unread by a server agent sharing an id. */
	serverUnreadFrom?: readonly string[];
}

/** Unread messages from the person's agents on servers (#2997). */
export interface ServerAgentUnread {
	serverAgents: number;
	serverUnreadFrom: readonly string[];
}

/** What every joined workspace holds for the person, each message counted
 * once. */
export function teamUnreadCount(state: TeamClientState, nowMs: number): TeamUnread {
	let channels = 0;
	let agents = 0;
	const unreadFrom = new Set<string>();
	for (const { workspace, listed: conversations, people } of state.workspaces.values()) {
		for (const listed of conversations.values()) {
			const unread = unreadForPerson(listed, nowMs);
			if (workspace.personal !== true || listed.conversation.kind !== "dm") {
				channels += unread;
				continue;
			}
			agents += unread;
			if (unread === 0) continue;
			for (const party of listed.conversation.parties ?? []) {
				const principal = people.get(party);
				if (principal?.kind === "agent" && principal.agentId !== undefined) unreadFrom.add(principal.agentId);
			}
		}
	}
	return { channels, agents, unreadFrom: [...unreadFrom].sort() };
}

/** What the person's agents on servers told them, from the direct
 * conversations list (#2997). This computer's backend is skipped here because
 * `teamUnreadCount` already counts it from the personal workspace. */
export function serverUnreadCount(
	rows: readonly Pick<DirectConversation, "source" | "unread" | "with">[],
): ServerAgentUnread {
	let serverAgents = 0;
	const serverUnreadFrom = new Set<string>();
	for (const row of rows) {
		if (row.source.profile === LOCAL_BACKEND_PROFILE || row.unread <= 0) continue;
		serverAgents += row.unread;
		for (const party of row.with) {
			if (party.kind === "agent" && party.agentId !== undefined) {
				serverUnreadFrom.add(party.agentId);
			}
		}
	}
	return { serverAgents, serverUnreadFrom: [...serverUnreadFrom].sort() };
}

/** Unread messages from the person's agents across this computer and their
 * servers (#2997). */
export function agentUnreadCount(
	unread: Pick<TeamUnread, "agents" | "serverAgents">,
): number {
	return unread.agents + (unread.serverAgents ?? 0);
}

/** How many of the agents in `needsYou` wait for the person with nothing
 * unread from them: one whose words wait unread counts once, as unread
 * (#2970, #2997). */
export function needYouOnly(
	needsYou: Iterable<string>,
	unread: Pick<TeamUnread, "unreadFrom" | "serverUnreadFrom">,
): number {
	const told = new Set(unread.unreadFrom);
	for (const agentId of unread.serverUnreadFrom ?? []) told.add(agentId);
	let count = 0;
	for (const agentId of needsYou) if (!told.has(agentId)) count += 1;
	return count;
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
