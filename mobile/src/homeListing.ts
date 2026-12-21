/**
 * What home lists, from every computer and server this phone asked, and what
 * the phone remembers of it across reads: when each agent came to rest, how a
 * computer's sidebar arranged a full Host's agents (#2247), and what each
 * computer's agents said to the person (#2824).
 */

import type { RestSighting } from "@/lib/agents/agentIdle";
import { type RecentSource, recentAgent, recentKey, recentList } from "@/lib/team/recentConversations";
import { type HubSessions, heldAgentKey, mergeLayouts, sourceOpenable, type UnifiedSource } from "./allSessions";
import { mergeSessions } from "./census";
import { type HomeRow, homeRowDisplayState, homeRows, markedAgentId, nextHomeRests } from "./homeProjection";
import { heldAccounts, oneOfEachAccount } from "./hostAccounts";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import { hubTitle } from "./hubs";
import type { HubLayout, HubRow, ServerRow } from "./ipc";
import { type LastConversation, sameConversation } from "./lastConversation";
import { personalCommands } from "./personalCommands";
import { createPersonalInbox } from "./personalInbox";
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
export function createHomeListing(state: () => ListingState, said: (hubId: string) => void) {
	let first: StartedTalk | undefined;
	const arrangements = createHostArrangements();
	const inbox = createPersonalInbox({
		query: personalCommands.hubPersonalQuery,
		watch: watchCommands.hubPersonalWatch,
		storage: localStorage,
		changed: said,
	});
	/**
	 * When this phone saw each listed agent come to rest, for the app's whole
	 * life (`nextHomeRests`). In memory only: a rest is timed from what this
	 * phone read, and a sighting kept across launches would date a rest nobody
	 * watched.
	 */
	let rests: ReadonlyMap<string, RestSighting> = new Map();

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
			rests,
			firstTalk: first?.key,
			said,
		};
	};
	return {
		current,
		/** A newly started conversation leads Work for as long as `leadingTalk`
		 * says, or until another New is sent. */
		started: (hubId: string, conversation: string) => {
			first = startedTalk(recentKey(hubId, conversation), state().lastConversation, inbox.sources());
		},
		/** Every row home lists, as it is now. */
		rows: () => homeRows(current(), Date.now()).rows,
		/** The way from a conversation to its agent (`agentWay`). */
		agentWay: (agentId: string, open: (source: UnifiedSource) => void) =>
			agentWay(homeRows(current(), Date.now(), true).rows, agentId, open),
		/** The key of an agent on a full Host's account, by the hub and session
		 * its screen came from (`heldAgentKey`). */
		heldAgent: (hubId: string, sessionId: string) => heldAgentKey(current(), hubId, sessionId),
		/** What home lists changed, whichever screen shows: remember it, so home
		 * only reads it. */
		landed(): void {
			arrangements.keep(arrangementsOf(current()), state().hubs);
			rests = nextHomeRests(rests, current(), Date.now());
			const { hubs, hubSessions, hubErrors } = state();
			inbox.observe(hubs.map((hub) => ({ id: hub.id, label: hubTitle(hub) })), hubSessions, hubErrors);
		},
		/** A conversation as this computer lists it. One that isn't listed yet, such
		 * as one whose alert just came, is looked for in a fresh read. */
		talk: async (hubId: string, conversation: string) => {
			const listed = () =>
				recentList(inbox.sources()).find(
					({ source, row }) => source.id === hubId && row.conversation === conversation,
				);
			return listed() ?? inbox.read(hubId).then(listed);
		},
		/** A conversation of this computer is open, or none. */
		showTalk: inbox.show,
		dispose: () => inbox.dispose(),
	};
}
