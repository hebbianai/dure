/**
 * What home lists, from every computer and server this phone asked, and what
 * the phone remembers of it across reads: when each agent came to rest, how a
 * computer's sidebar arranged a full Host's agents (#2247), and what each
 * computer's agents said to the person (#2824).
 */

import type { RestSighting } from "@/lib/agents/agentIdle";
import { recentKey, recentList } from "@/lib/team/recentConversations";
import { type HubSessions, heldAgentKey, mergeLayouts, sourceOpenable, type UnifiedSource } from "./allSessions";
import { mergeSessions } from "./census";
import { type HomeRow, homeRowDisplayState, homeRows, markedAgentId, nextHomeRests } from "./homeProjection";
import { heldAccounts, oneOfEachAccount } from "./hostAccounts";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import { hubTitle } from "./hubs";
import type { HubLayout, HubRow, ServerRow } from "./ipc";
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

/** What of the app's state home's list is made of. */
interface ListingState {
	readonly reports?: Parameters<typeof mergeSessions>[0];
	readonly serverListings: Parameters<typeof mergeSessions>[1];
	readonly hubs: readonly HubRow[];
	readonly servers: readonly ServerRow[];
	readonly hubSessions: Readonly<Record<string, HubSessions>>;
	readonly hubErrors: Readonly<Record<string, string>>;
	readonly hubLayouts: Record<string, HubLayout>;
}

/** @param said is told that a computer's agents said something, or that what
 * they said was read. */
export function createHomeListing(state: () => ListingState, said: (hubId: string) => void) {
	let firstTalk: string | undefined;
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
		const { reports, serverListings, hubs, servers, hubSessions, hubLayouts } = state();
		const listings = Object.values(hubSessions);
		const held = heldAccounts(hubs, servers, listings, hubTitle);
		return {
			census: reports ? mergeSessions(reports, serverListings) : [],
			hubs: listings,
			held,
			layout: mergeLayouts(hubLayouts),
			arranged: arrangements.current(),
			rests,
			firstTalk,
			said: oneOfEachAccount(inbox.sources(), held.hubs),
		};
	};
	return {
		current,
		/** A newly started conversation leads Work until another New is sent. */
		started: (hubId: string, conversation: string) => { firstTalk = recentKey(hubId, conversation); },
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
