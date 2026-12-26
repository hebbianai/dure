/**
 * What home lists, from every computer and server this phone asked, and what
 * the phone remembers of it across reads: how a computer's sidebar arranged a
 * full Host's agents (#2247), and what each computer's agents said to the
 * person (#2824).
 */

import { type RecentSource, recentAgent, recentKey, recentList } from "@/lib/team/recentConversations";
import { type HubSessions, heldAgentKey, mergeLayouts, sourceOpenable, type UnifiedSource } from "./allSessions";
import type { ApprovalGate } from "./approvalGate";
import { mergeSessions } from "./census";
import { type CompletedTerminalTurn, opensChatOnly } from "./chat";
import { queueKey } from "./chatQueue";
import { createHomeChatRequests } from "./homeChatRequests";
import { type HomeRow, homeRowDisplayState, homeRows, markedAgentId, openRequests } from "./homeProjection";
import { accountId, heldAccounts, oneOfEachAccount } from "./hostAccounts";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import { hubTitle } from "./hubs";
import { t } from "./i18n";
import { type HubLayout, type HubRow, type ServerRow, ipc } from "./ipc";
import { type LastConversation, sameConversation } from "./lastConversation";
import type { NewResult } from "./newAgent";
import { type OpenProblem, type PersonalTalk, personalCommands, readPersonal } from "./personalCommands";
import { createPersonalInbox } from "./personalInbox";
import { unconfirmedTalks } from "./personalKept";
import { sessionRestingSince } from "./sessionRows";
import { agentPlace, personalPlaces } from "./personalPlaces";
import { createSecretEnds } from "./secretEnds";
import { attachPullToRefresh } from "./pullToRefresh";
import { watchCommands } from "./watchCommands";
import { workRowState } from "./workList";

/** The way from a conversation to its agent: its project, and its session,
 * where home lists the agent and its session opens; and whether it works
 * now, as its row's mark says. */
export function agentWay(
	rows: readonly HomeRow[],
	agentId: string,
	open: (source: UnifiedSource) => void,
	place?: string,
): { readonly project?: string; readonly open?: () => void; readonly terminal?: UnifiedSource; readonly works?: true } {
	const view = rows.find((view) =>
		markedAgentId(view) === agentId && (place === undefined || agentPlace(view.row.source) === accountId(place, view.pairings)),
	);
	if (!view) return {};
	const { source } = view.row;
	const opens = sourceOpenable(source);
	return {
		...(homeRowDisplayState(view) === "working" ? { works: true } : {}),
		...(view.projectName ? { project: view.projectName } : {}),
		...(opens ? { open: () => open(source) } : {}),
		...(opens && !opensChatOnly(source.session) && workRowState(view) !== "exited" ? { terminal: source } : {}),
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
		readonly turnChanged?: () => void;
		readonly changed: () => void;
		readonly approvalGate: () => ApprovalGate;
		readonly readAgain: () => void;
	},
) {
	// Only the terminal's own Chat can confirm a final response. A catalog
	// count identifies that observation, but cannot establish one: a canceled
	// turn can leave the preceding count in place. Keep no transcript or text.
	const turns = new Map<string, CompletedTerminalTurn & { agent: string; activityAt?: number; restedAt?: number }>();
	function listedSession(key: string) {
		for (const hub of Object.values(state().hubSessions)) {
			if (!hub.reachable) continue;
			const session = hub.sessions.find((s) => queueKey(hub.hubId, s.box_id, s.workspace_id, s.session_id) === key);
			if (session) return session;
		}
	}
	function confirmedKey(view: HomeRow): string | undefined {
		const { source } = view.row;
		if (source.kind !== "hub" || !source.reachable || source.session.agent_chat || !view.agentId ||
			view.need || view.asksLead || workRowState(view) !== "waiting") return;
		const session = source.session;
		const key = queueKey(source.hubId, session.box_id, session.workspace_id, session.session_id);
		const turn = turns.get(key);
		if (!turn || turn.agent !== view.agentId || turn.epoch !== session.terminal_epoch ||
			turn.provider !== session.provider_id || session.failure) return;
		// A rested terminal's recorded transcript belongs to its exact stopped
		// generation. There is no live Host to report a count for it.
		const restedAt = sessionRestingSince(session);
		if (turn.restedAt !== undefined) return turn.restedAt === restedAt ? key : undefined;
		// A change between two idle readings can be a turn that started and
		// was cut off. Activity only invalidates a cached result, never dates it.
		if (restedAt === undefined && (!session.ready || view.displayState !== "waiting")) return;
		if (view.activityAt === turn.activityAt && view.read?.terminalEpoch === turn.epoch && view.read.turns === turn.turns)
			return key;
	}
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
			...(turns.size ? {
				completed: (view: HomeRow) => confirmedKey(view) !== undefined,
				notSent: unconfirmedTalks(localStorage),
			} : {}),
			said,
			...(chatRequests ? { chatPending: chatRequests.pending() } : {}),
		};
	};
	const listed = (id: string, conversation: string) =>
		recentList(inbox.sources()).find(({ source, row }) => source.id === id && row.conversation === conversation);
	/** An alert may arrive before its conversation is listed. Look again then. */
	const talk = async (id: string, conversation: string) =>
		listed(id, conversation) ?? inbox.read(id).then(() => listed(id, conversation));
	return {
		current,
		talk,
		turn(key: string, result: CompletedTerminalTurn | undefined) {
			const before = turns.get(key);
			const session = result && listedSession(key);
			const agent = session?.presentation?.agentId;
			if (!result || !session || !agent || session.agent_chat || result.epoch !== session.terminal_epoch) {
				if (!turns.delete(key)) return;
			} else {
				const activityAt = session.presentation?.activityAt;
				const restedAt = sessionRestingSince(session);
				if (before && before.agent === agent && before.epoch === result.epoch && before.turns === result.turns &&
					before.provider === result.provider && before.activityAt === activityAt && before.restedAt === restedAt) return;
				turns.set(key, { ...result, agent, activityAt, restedAt });
			}
			chat?.turnChanged?.();
		},
		/** Ask the same place that listed the agent, even when another lists the same ID. */
		async openWith(id: string, agentId: string, target: { name: string; label: string }): Promise<PersonalTalk | { problem: OpenProblem }> {
			const unavailable = { problem: { text: t("agentChat.refused.unavailable"), gone: false } };
			try {
				const answer = await personalCommands.hubPersonalCommand(id, { do: "open", agentId });
				const opened = readPersonal(answer, ({ conversation, principal }) => ({ conversation, principal }));
				if ("refused" in opened)
					return opened.refused.reason === "computer.agent_unknown"
						? { problem: { text: t("agentChat.refused.agentNotFound"), gone: true } }
						: unavailable;
				const { conversation, principal } = opened;
				if (typeof conversation !== "string" || !conversation) return unavailable;
				if (typeof principal !== "string" || !principal) return (await talk(id, conversation)) ?? unavailable;
				const known = listed(id, conversation);
				if (known) return known;
				// The computer may have had no conversation until now, and was
				// set aside: ask it again, so that the answer shows (#4199).
				void inbox.read(id);
				// A new conversation, or one outside the recent page, has no
				// known read position. Open supplies its parties for the screen.
				return {
					key: recentKey(id, conversation),
					source: { id, label: target.label },
					row: { conversation, kind: "dm", with: [{ kind: "agent", agentId, principal, name: target.name }] },
				};
			} catch {
				return unavailable;
			}
		},
		/** A newly started conversation leads Work for as long as `leadingTalk`
		 * says, or until another New is sent. */
		started: async (hubId: string, result: NewResult) => {
			const conversation = result.conversation?.conversation;
			const receipt = result.receipt;
			if (!conversation || !receipt) throw new Error("The new conversation is not committed");
			const found = await talk(hubId, conversation);
			if (!found) throw new Error("The new conversation could not be read yet");
			first = startedTalk(recentKey(hubId, conversation), state().lastConversation, inbox.sources());
			const parties = found.row.with.map((party) =>
				party.agentId === receipt.plan.agentId ? { ...party, name: receipt.plan.request.agentName } : party,
			);
			return { ...found, row: { ...found.row, with: parties } };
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
		agentWay: (agentId: string, place: string, open: (source: UnifiedSource) => void) =>
			agentWay(homeRows(current()).rows, agentId, open, place),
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
			if (turns.size || chatRequests) {
				const { rows } = homeRows(now);
				if (turns.size) {
					const valid = new Set(rows.map(confirmedKey));
					for (const key of turns.keys()) if (!valid.has(key)) turns.delete(key);
				}
				chatRequests?.observe(openRequests(rows, now.chatPending));
			}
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
