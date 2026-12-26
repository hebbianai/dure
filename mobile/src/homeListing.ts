/**
 * What home lists, from every computer and server this phone asked, and what
 * the phone remembers of it across reads: how a computer's sidebar arranged a
 * full Host's agents (#2247), and what each computer's agents said to the
 * person (#2824).
 */

import { type RecentSource, recentAgent, recentKey, recentList } from "@/lib/team/recentConversations";
import { type HubSessions, type UnifiedRow, heldAgentKey, mergeLayouts, sourceOpenable, type UnifiedSource } from "./allSessions";
import type { ApprovalGate } from "./approvalGate";
import { mergeSessions } from "./census";
import { createHomeChatRequests } from "./homeChatRequests";
import { type HomeRow, homeRowDisplayState, homeRows, markedAgentId, needsYou } from "./homeProjection";
import { heldAccounts, oneOfEachAccount } from "./hostAccounts";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import { hubTitle } from "./hubs";
import { type HubLayout, type HubRow, type ServerRow, ipc } from "./ipc";
import { type LastConversation, sameConversation } from "./lastConversation";
import { personalCommands, readPersonal } from "./personalCommands";
import iconMessage from "./assets/icon-message-square.svg";
import { t } from "./i18n";
import type { RowMenuItem } from "./sessionRowMenu";
import { createPersonalInbox } from "./personalInbox";
import { ownAgent, type PersonalTalk, personalPlaces } from "./personalPlaces";
import { createSecretEnds } from "./secretEnds";
import { attachPullToRefresh } from "./pullToRefresh";
import { watchCommands } from "./watchCommands";

/** The way from a conversation to its agent: its project, and its session,
 * where home lists the agent and its session opens; and whether it works
 * now, as its row's mark says. */
export function agentWay(
	rows: readonly HomeRow[],
	agentId: string,
	open: (source: UnifiedSource) => void,
): { readonly project?: string; readonly open?: () => void; readonly works?: true } {
	const view = rows.find((row) => markedAgentId(row) === agentId);
	if (!view) return {};
	const { source } = view.row;
	return {
		...(homeRowDisplayState(view) === "working" ? { works: true } : {}),
		...(view.projectName ? { project: view.projectName } : {}),
		...(sourceOpenable(source) ? { open: () => open(source) } : {}),
	};
}

/** The conversation the person just started from New (#3125), while it leads
 * Work: on top of all, ahead of what waits. */
export interface StartedTalk {
	/** Its key (`recentKey`). */
	readonly key: string;
	/** Its newest word's number when it started: a later word from its agent
	 * is the agent's first answer. */
	readonly seq?: number;
	/** The conversation that was open when it started. */
	readonly before?: LastConversation;
	/** The person has had it open since. */
	readonly opened?: true;
}

/** The conversation `key`, started now over the open one, as its computer
 * lists it. */
export function startedTalk(
	key: string,
	before: LastConversation | undefined,
	said: readonly RecentSource[],
): StartedTalk {
	const seq = recentList(said).find((each) => each.key === key)?.row.newest.seq;
	return { key, ...(seq === undefined ? {} : { seq }), ...(before ? { before } : {}) };
}

/** The started conversation while it still leads Work: until its agent first
 * answers, or the person opens another conversation, whichever comes first.
 * Then it stands in its group as any other, for good: it would otherwise
 * stand above what really waits forever. `open` is the conversation last
 * open. */
export function leadingTalk(
	started: StartedTalk | undefined,
	open: LastConversation | undefined,
	said: readonly RecentSource[],
): StartedTalk | undefined {
	if (!started) return undefined;
	const row = recentList(said).find((each) => each.key === started.key)?.row;
	const answered =
		row !== undefined &&
		row.newest.author === recentAgent(row)?.principal &&
		(started.seq === undefined || row.newest.seq > started.seq);
	if (answered) return undefined;
	if (open !== undefined && "talk" in open && open.talk === started.key)
		return started.opened ? started : { ...started, opened: true };
	// Not opened yet, it leads while the conversation it started over is
	// still the open one.
	return !started.opened && sameConversation(open, started.before) ? started : undefined;
}

/** What of the app's state home's list is made of. */
interface ListingState {
	readonly reports?: Parameters<typeof mergeSessions>[0];
	readonly serverListings: Parameters<typeof mergeSessions>[1];
	readonly hubs: readonly HubRow[];
	readonly servers: readonly ServerRow[];
	readonly hubSessions: Readonly<Record<string, HubSessions>>;
	readonly hubErrors: Readonly<Record<string, string>>;
	readonly hubLayouts: Record<string, HubLayout>;
	/** The conversation last open (`lastConversation.ts`). */
	readonly lastConversation?: LastConversation;
}

/** @param said is told that a computer's agents said something, or that what
 * they said was read. */
export function createHomeListing(
	state: () => ListingState,
	said: (hubId: string) => void,
	chat?: {
		readonly visible: () => boolean;
		readonly changed: () => void;
		readonly approvalGate: () => ApprovalGate;
		readonly readAgain: () => void;
	},
) {
	let first: StartedTalk | undefined;
	const ends = chat && createSecretEnds(chat.visible);
	const arrangements = createHostArrangements();
	const chatRequests = chat
		? createHomeChatRequests({
				read: ipc.hubAgentChatTimeline,
				approvalGate: chat.approvalGate,
				changed: chat.changed,
				readAgain: chat.readAgain,
			})
		: undefined;
	const inbox = createPersonalInbox({
		query: personalCommands.hubPersonalQuery,
		watch: watchCommands.hubPersonalWatch,
		storage: localStorage,
		changed: said,
	});
	const current = () => {
		const { reports, serverListings, hubs, servers, hubSessions, hubLayouts, lastConversation } = state();
		const listings = Object.values(hubSessions);
		const held = heldAccounts(hubs, servers, listings, hubTitle);
		const said = oneOfEachAccount(inbox.sources(), held.hubs);
		// Read here, where every draw of the list passes: once it leads no
		// longer, it doesn't lead again.
		first = leadingTalk(first, lastConversation, said);
		return {
			census: reports ? mergeSessions(reports, serverListings) : [],
			hubs: listings,
			held,
			layout: mergeLayouts(hubLayouts),
			arranged: arrangements.current(),
			firstTalk: first?.key,
			said,
			...(chatRequests ? { chatPending: chatRequests.pending() } : {}),
		};
	};
	/** A conversation its computer lists. One just opened may still have no messages. */
	async function talk(hubId: string, conversation: string) {
		const key = recentKey(hubId, conversation);
		const listed = () => recentList(inbox.sources()).find((each) => each.key === key);
		return listed() ?? inbox.read(hubId).then(listed);
	}

	async function openWith(hubId: string, agentId: string, name: string): Promise<PersonalTalk> {
		const hub = state().hubSessions[hubId];
		if (!hub?.personal) throw new Error("Messages are not offered");
		const outcome = await personalCommands.hubPersonalCommand(hubId, { do: "open", agentId });
		const opened = readPersonal<{ conversation: string; principal: string }>(outcome, ({ conversation, principal }) =>
			typeof conversation === "string" && conversation && typeof principal === "string" && principal
				? { conversation, principal }
				: { refused: { reason: "unreadable" } },
		);
		if ("refused" in opened) throw new Error(opened.refused.reason);
		const { conversation, principal } = opened;
		// Refresh even a place set aside before open, so its watch resumes.
		return (await talk(hubId, conversation)) ?? {
			key: recentKey(hubId, conversation),
			source: { id: hubId, label: hub.hubLabel },
			row: { conversation, kind: "dm", with: [{ kind: "agent", principal, agentId, name }], lastReadSeq: 0 },
		};
	}

	return {
		current,
		talk,
		openWith,
		/** A listed conversation already opens on a tap of its Work row. */
		messageMenu(row: UnifiedRow, write: (hubId: string, agentId: string) => void): RowMenuItem[] {
			const agent = ownAgent(row);
			if (!agent || !state().hubSessions[agent.hubId]?.personal) return [];
			const listed = recentList(inbox.sources()).some(({ source, row }) =>
				source.id === agent.hubId && recentAgent(row)?.agentId === agent.agentId,
			);
			return listed ? [] : [{
				id: "message", label: t("chat.composer.placeholder"), icon: iconMessage,
				run: () => write(agent.hubId, agent.agentId),
			}];
		},
		/** A newly started conversation leads Work for as long as `leadingTalk`
		 * says, or until another New is sent. */
		started: (hubId: string, conversation: string) => {
			first = startedTalk(recentKey(hubId, conversation), state().lastConversation, inbox.sources());
		},
		/** Every row home lists, as it is now. */
		rows: () => homeRows(current()).rows,
		/** This phone's answers to waiting chat-owned agent requests (`homeChatRequests.ts`). */
		chatAnswers: () => chatRequests?.answers() ?? {},
		/** Answers a waiting chat-owned agent's request in place (#2471). */
		answerChat: (
			card: Parameters<NonNullable<typeof chatRequests>["answer"]>[0],
			requestId: string,
			value: Parameters<NonNullable<typeof chatRequests>["answer"]>[2],
		) => chatRequests?.answer(card, requestId, value) ?? Promise.resolve(false),
		/** Whether each place answers (`PersonalInbox.reach`). */
		reach: () => inbox.reach(),
		/** The way from a conversation to its agent (`agentWay`). */
		agentWay: (agentId: string, open: (source: UnifiedSource) => void) =>
			agentWay(homeRows(current()).rows, agentId, open),
		/** The key of an agent on a full Host's account, by the hub and session
		 * its screen came from (`heldAgentKey`). */
		heldAgent: (hubId: string, sessionId: string) => heldAgentKey(current(), hubId, sessionId),
		bind(view: HTMLElement, refresh: () => void) {
			const body = view.querySelector<HTMLElement>(".home__body");
			const strip = body?.querySelector<HTMLElement>(".home__pull");
			ends?.mount(strip);
			if (body && strip) attachPullToRefresh(body, strip, refresh, () => body.scrollTop);
		},
		/** What home lists changed, whichever screen shows: remember it, so home
		 * only reads it. */
		landed(): void {
			const now = current();
			ends?.listed(now.hubs);
			arrangements.keep(arrangementsOf(now), state().hubs);
			const { hubs, hubSessions, hubErrors } = state();
			const paired = hubs.map((hub) => ({ id: hub.id, label: hubTitle(hub) }));
			inbox.observe(personalPlaces(paired, hubSessions, now.held.boxes), hubSessions, hubErrors);
			chatRequests?.observe(needsYou(homeRows(now).rows, now.chatPending));
		},
		/** A conversation of this computer is open, or none. */
		showTalk: inbox.show,
		dispose: () => {
			ends?.dispose();
			inbox.dispose();
			chatRequests?.dispose();
		},
	};
}
