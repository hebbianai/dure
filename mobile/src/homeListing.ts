/**
 * What home lists, from every computer and server this phone asked, and what
 * the phone remembers of it across reads: how a computer's sidebar arranged a
 * full Host's agents (#2247), and what each computer's agents said to the
 * person (#2824).
 */

import { type RecentSource, recentAgent, recentKey, recentList } from "@/lib/team/recentConversations";
import type { WorkListChoices } from "@/lib/work/workSections";
import { type HubSessions, flattenRows, heldAgentKey, mergeLayouts, sourceOpenable, type UnifiedSource } from "./allSessions";
import type { ApprovalGate } from "./approvalGate";
import { mergeSessions } from "./census";
import { opensChatOnly } from "./chat";
import { createFaultChoices } from "./faultChoices";
import { createUnfinishedChoices } from "./unfinishedChoices";
import { createHomeChatRequests } from "./homeChatRequests";
import { followWorkingMinutes, workingTurn } from "./workingTurn";
import { type HomeRow, homeRows, markedAgentId, type NeedsYouCard, openRequests } from "./homeProjection";
import { accountId, heldAccounts, oneOfEachAccount } from "./hostAccounts";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import { hubTitle } from "./hubs";
import { t } from "./i18n";
import { type HubLayout, type HubRow, type ServerRow, ipc } from "./ipc";
import { type LastConversation, sameConversation } from "./lastConversation";
import { createModelOfferPresses } from "./modelOfferPresses";
import { UNSAID } from "../../cli/lib/contracts/start-place.mjs";
import type { LaunchNotice, NewResult, PlaceNotice } from "./newAgent";
import { type OpenProblem, type PersonalTalk, personalCommands, readPersonal } from "./personalCommands";
import { createPersonalInbox } from "./personalInbox";
import { keepWorkChoices, keptWorkChoices, unconfirmedTalks } from "./personalKept";
import { agentPlace, personalPlaces } from "./personalPlaces";
import { serverForBox, serverName } from "./servers";
import { createSecretEnds } from "./secretEnds";
import { attachPullToRefresh } from "./pullToRefresh";
import { watchCommands } from "./watchCommands";
import { createWorkMessageSearch } from "./workMessageSearch";
import { projectWork, workItems, workRowState } from "./workList";
import type { Notice } from "./toast";
import { workQueueCommands } from "./workQueueCommands";
import { createWorkQueueController } from "./workQueueController";

/** The person's first message to an agent whose account or place Dure chose,
 * and why. */
export interface Launch {
	readonly seq: number;
	readonly notice?: LaunchNotice;
	readonly place?: { readonly notice: PlaceNotice; readonly providerId?: string; readonly computer: string };
}
/** By conversation, while the app runs. */
const launches = new Map<string, Launch>();
export const launchOf = (key: string): Launch | undefined => launches.get(key);

/** The way from a conversation to its agent: its project, and its session,
 * where home lists the agent and its session opens; and whether it works
 * now, as its row's mark says. */
export function agentWay(
	rows: readonly HomeRow[],
	agentId: string,
	open: (source: UnifiedSource) => void,
	place?: string,
): { readonly project?: string; readonly open?: () => void; readonly terminal?: UnifiedSource; readonly works?: ReturnType<typeof workingTurn> } {
	const view = rows.find((view) =>
		markedAgentId(view) === agentId && (place === undefined || agentPlace(view.row.source) === accountId(place, view.pairings)),
	);
	if (!view) return {};
	const { source } = view.row;
	const opens = sourceOpenable(source);
	const state = workRowState(view);
	return {
		...(state === "working" || (state === "waiting" && view.compactingSinceMs !== undefined) ? { works: workingTurn(view) } : {}),
		...(view.projectName ? { project: view.projectName } : {}),
		...(opens ? { open: () => open(source) } : {}),
		...(opens && !opensChatOnly(source.session) && state !== "exited" ? { terminal: source } : {}),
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
	readonly censusBusy?: boolean;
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

/** Keep the computer's identifiers intact for replies and session commands. */
function namedListing(hub: HubSessions, servers: readonly ServerRow[]): HubSessions {
	if (!servers.some(row => row.granted_by?.includes(hub.hubId))) return hub;
	const name = (id: string) => {
		const row = serverForBox(servers, hub.hubId, id);
		return row && serverName(row);
	};
	return {
		...hub,
		sessions: hub.sessions.map(session => {
			const presentation = session.presentation;
			const box = session.runs_on ?? session.box_id;
			const row = serverForBox(servers, hub.hubId, box);
			if (!row) return session;
			const label = serverName(row);
			return {
				...session, box_label: label, boxLabelHubId: row.display_hub_id,
				...(presentation?.hostId === box && { presentation: { ...presentation, hostLabel: label } }),
			};
		}),
		boxes: hub.boxes?.map(box => ({ ...box, box_label: name(box.box_id) ?? box.box_label })),
		keyAsks: hub.keyAsks?.map(ask => ({ ...ask, host_label: name(ask.host_id) ?? ask.host_label })),
		folderQuestions: hub.folderQuestions?.map(question => {
			const server = question.server;
			return server ? { ...question, server: { ...server, name: name(server.id) ?? server.name } } : question;
		}),
	};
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
		/** Settles once the computers were read. */
		readonly readAgain: () => Promise<void>;
		readonly queue?: {
			readonly report: (notice: string | Notice, ms?: number) => void;
			readonly error: (notice: string | Notice) => void;
			readonly showFolderQuestion: (hubId: string, operationId: string) => void;
		};
	},
) {
	let first: StartedTalk | undefined;
	let stopMinutes: (() => void) | undefined;
	/** The list a pull was bound to: one that stands through a render is bound once. */
	let pulled: HTMLElement | undefined;
	const ends = chat && createSecretEnds(chat.visible);
	const arrangements = createHostArrangements();
	const workQueue = chat?.queue
		? createWorkQueueController({
				list: workQueueCommands.hubAgentSpawnQueueList,
				get: workQueueCommands.hubAgentSpawnQueueGet,
				startNow: workQueueCommands.hubAgentSpawnQueueStartNow,
				reorder: workQueueCommands.hubAgentSpawnQueueReorder,
				remove: workQueueCommands.hubAgentSpawnQueueRemove,
				undo: workQueueCommands.hubAgentSpawnQueueUndo,
				refreshHubs: chat.readAgain,
				showFolderQuestion: chat.queue.showFolderQuestion,
				report: chat.queue.report,
				error: chat.queue.error,
				changed: chat.changed,
			})
		: undefined;
	const chatRequests = chat
		? createHomeChatRequests({
				read: ipc.hubAgentChatTimeline,
				approvalGate: chat.approvalGate,
				changed: chat.changed,
				readAgain: () => void chat.readAgain(),
			})
		: undefined;
	const modelOffers = chat && createModelOfferPresses({
		apply: ipc.hubSetAgentSetting,
		hubs: () => Object.values(state().hubSessions),
		refresh: chat.readAgain,
		changed: chat.changed,
	});
	const faultChoices = chat && createFaultChoices(chat);
	const unfinishedChoices = chat && createUnfinishedChoices(chat);
	const messages = createWorkMessageSearch(personalCommands.hubPersonalQuery);
	const inbox = createPersonalInbox({
		query: personalCommands.hubPersonalQuery,
		watch: watchCommands.hubPersonalWatch,
		storage: localStorage,
		changed: (id) => {
			messages.listed(inbox.sources());
			said(id);
		},
	});
	const current = () => {
		const { reports, serverListings, hubs, servers, hubSessions, hubLayouts, lastConversation } = state();
		// Project fresh phone names onto both routes, including cached sessions.
		// Keep the computer's box IDs for commands and conversation keys.
		const listings = Object.values(hubSessions).map(hub => namedListing(hub, servers));
		const names = new Map(servers.map(row => [row.id, serverName(row)]));
		const held = heldAccounts(hubs, servers, listings, hubTitle);
		const said = oneOfEachAccount(inbox.sources(), held.hubs);
		// Read here, where every draw of the list passes: once it leads no
		// longer, it doesn't lead again.
		first = leadingTalk(first, lastConversation, said);
		const sources = {
			census: reports ? mergeSessions(reports, serverListings).map(row => ({
				...row, serverLabel: names.get(row.serverId) ?? row.serverLabel,
			})) : [],
			hubs: listings,
			held,
			arranged: arrangements.current(),
		};
		return {
			...sources,
			layout: mergeLayouts(hubLayouts, sources),
			firstTalk: first?.key,
			choices: keptWorkChoices(localStorage),
			notSent: unconfirmedTalks(localStorage),
			said,
			...(workQueue
				? {
						queued: workQueue.entries(listings, state().hubErrors),
						pendingQueueUndos: workQueue.pendingUndos(),
					}
				: {}),
			...(chatRequests ? { chatPending: chatRequests.pending(), chatFailures: chatRequests.failures() } : {}),
			...(unfinishedChoices ? { unfinishedChoices } : {}),
		};
	};
	const listed = (id: string, conversation: string) =>
		recentList(inbox.sources()).find(({ source, row }) => source.id === id && row.conversation === conversation);
	/** An alert may arrive before its conversation is listed. Look again then. */
	const talk = async (id: string, conversation: string) =>
		listed(id, conversation) ?? inbox.read(id).then(() => listed(id, conversation));
	/** Ask the same place that listed the agent, even when another lists the same ID. */
	const openWith = async (
		id: string,
		agentId: string,
		target: { name: string; label: string },
	): Promise<PersonalTalk | { problem: OpenProblem }> => {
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
	};
	return {
		current,
		messages,
		hideRemoved(mark: WorkListChoices["hidden"]) {
			const choices = keptWorkChoices(localStorage);
			const hidden = { ...choices.hidden };
			// A later decline for the same agent belongs at the newest end of the bound.
			for (const key of Object.keys(mark)) delete hidden[key];
			keepWorkChoices(localStorage, { ...choices, hidden: { ...hidden, ...mark } });
		},
		talk,
		openWith,
		/** A newly started conversation leads Work for as long as `leadingTalk`
		 * says, or until another New is sent. */
		started: async (hubId: string, result: NewResult) => {
			const conversation = result.conversation?.conversation;
			const receipt = result.receipt;
			if (!conversation || !receipt) throw new Error("The new conversation is not committed");
			const { agentId, request } = receipt.plan;
			const recent = await talk(hubId, conversation);
			const hub = state().hubs.find(({ id }) => id === hubId);
			// A kept start can be older than all that the recent page lists:
			// its agent then names the conversation.
			const found = recent
				? { ...recent, row: { ...recent.row, with: recent.row.with.map((party) =>
						party.agentId === agentId ? { ...party, name: request.agentName } : party,
					) } }
				: await openWith(hubId, agentId, { name: request.agentName, label: hub ? hubTitle(hub) : "" });
			if ("problem" in found) throw new Error("The new conversation could not be read yet");
			first = startedTalk(found.key, state().lastConversation, inbox.sources());
			const notice = result.accountNotice?.name === undefined ? undefined : result.accountNotice;
			const said = result.placeNotice;
			const place = said && !UNSAID.has(said.why?.reason ?? "")
				? { notice: said, providerId: request.providerId, computer: hub ? hubTitle(hub) : "" }
				: undefined;
			const seq = result.conversation?.seq;
			if (seq !== undefined && (notice || place)) launches.set(found.key, { seq, notice, place });
			return found;
		},
		/** Every row home lists, as it is now. */
		rows: () => homeRows(current()).rows,
		items: () => workItems(projectWork(current()).list),
		/** Every session on the home list, remembered listings folded in:
		 * a menu over a machine that stopped answering must still find its row. */
		listedRows: () => flattenRows(current()),
		/** This phone's answers to waiting chat-owned agent requests (`homeChatRequests.ts`). */
		chatAnswers: () => chatRequests?.answers() ?? {},
		/** Answers a waiting chat-owned agent's request in place (#2471). */
		answerChat: (
			card: Parameters<NonNullable<typeof chatRequests>["answer"]>[0],
			requestId: string,
			value: Parameters<NonNullable<typeof chatRequests>["answer"]>[2],
		) => chatRequests?.answer(card, requestId, value) ?? Promise.resolve(false),
		/** Sends the message of a chat-owned agent's failed turn once more. */
		retryTurn: (card: NeedsYouCard) => chatRequests?.retry(card) ?? Promise.resolve(false),
		/** The model a stopped agent can go on with, and its press (#4621). */
		modelOffer: (card: NeedsYouCard) => modelOffers?.(card),
		/** The choice for an agent that goes on after a fault (`faultChoices.ts`). */
		faultChoices,
		/** Dismissals and Go on state for unfinished agents (`unfinishedChoices.ts`). */
		unfinishedChoices,
		/** Waiting new-agent starts and detail sheet actions (`workQueueController.ts`). */
		queue: workQueue,
		/** Whether each place answers (`PersonalInbox.reach`). */
		reach: () => inbox.reach(),
		/** The way from a conversation to its agent (`agentWay`). */
		agentWay: (agentId: string, place: string, open: (source: UnifiedSource) => void) =>
			agentWay(homeRows(current()).rows, agentId, open, place),
		/** The key of an agent on a full Host's account, by the hub and session
		 * its screen came from (`heldAgentKey`). */
		heldAgent: (hubId: string, sessionId: string) => heldAgentKey(current(), hubId, sessionId),
		// The home list can be pulled to ask again. Bind after each render,
		// outside the view, because the view no longer owns the node it returned.
		// The gesture lives only as long as its element.
		bind(view: HTMLElement, refresh: () => void) {
			const body = view.querySelector<HTMLElement>(".home__body");
			const strip = body?.querySelector<HTMLElement>(".home__pull");
			stopMinutes?.();
			stopMinutes = body && !body.querySelector(".work-results") ? followWorkingMinutes(body) : undefined;
			ends?.mount(strip);
			if (!body || !strip || body === pulled) return;
			pulled = body;
			attachPullToRefresh(body, strip, () => {
				if (!state().censusBusy) refresh();
			}, () => body.scrollTop);
		},
		/** What home lists changed, whichever screen shows: remember it, so home
		 * only reads it. */
		landed({ readQueue = true } = {}): void {
			const now = current();
			ends?.listed(now.hubs);
			arrangements.keep(arrangementsOf(now), state().hubs);
			const { hubs, hubSessions, hubErrors } = state();
			const paired = hubs.map((hub) => ({ id: hub.id, label: hubTitle(hub) }));
			const places = personalPlaces(paired, Object.fromEntries(now.hubs.map(hub => [hub.hubId, hub])), now.held.boxes);
			inbox.observe(places, hubSessions, hubErrors);
			if (readQueue) workQueue?.observe(Object.values(hubSessions), hubErrors);
			messages.observe(places, hubSessions, hubErrors, now.held.hubs, now.said);
			chatRequests?.observe(openRequests(homeRows(now).rows, now.chatPending, now.chatFailures));
		},
		/** A conversation of this computer is open, or none. */
		showTalk: inbox.show,
		readTalks: inbox.read,
		dispose: () => {
			stopMinutes?.();
			ends?.dispose();
			messages.stop();
			inbox.dispose();
			workQueue?.dispose();
			chatRequests?.dispose();
		},
	};
}
