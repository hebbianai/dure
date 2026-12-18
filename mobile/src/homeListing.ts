/**
 * What home lists, from every computer and server this phone asked, and what
 * the phone remembers of it across reads: when each agent came to rest, and
 * how a computer's sidebar arranged a full Host's agents (#2247).
 */

import type { RestSighting } from "@/lib/agents/agentIdle";
import { type HubSessions, heldAgentKey, mergeLayouts } from "./allSessions";
import { mergeSessions } from "./census";
import { nextHomeRests } from "./homeProjection";
import { heldAccounts } from "./hostAccounts";
import { arrangementsOf, createHostArrangements } from "./hostArrangement";
import { hubTitle } from "./hubs";
import type { HubLayout, HubRow, ServerRow } from "./ipc";

/** What of the app's state home's list is made of. */
interface ListingState {
	readonly reports?: Parameters<typeof mergeSessions>[0];
	readonly serverListings: Parameters<typeof mergeSessions>[1];
	readonly hubs: readonly HubRow[];
	readonly servers: readonly ServerRow[];
	readonly hubSessions: Readonly<Record<string, HubSessions>>;
	readonly hubLayouts: Record<string, HubLayout>;
}

export function createHomeListing(state: () => ListingState) {
	const arrangements = createHostArrangements();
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
		return {
			census: reports ? mergeSessions(reports, serverListings) : [],
			hubs: listings,
			held: heldAccounts(hubs, servers, listings, hubTitle),
			layout: mergeLayouts(hubLayouts),
			arranged: arrangements.current(),
		};
	};
	return {
		current,
		rests: () => rests,
		/** The key of an agent on a full Host's account, by the hub and session
		 * its screen came from (`heldAgentKey`). */
		heldAgent: (hubId: string, sessionId: string) => heldAgentKey(current(), hubId, sessionId),
		/** What home lists changed, whichever screen shows: remember it, so home
		 * only reads it. */
		landed(): void {
			arrangements.keep(arrangementsOf(current()), state().hubs);
			rests = nextHomeRests(rests, current(), Date.now());
		},
	};
}
