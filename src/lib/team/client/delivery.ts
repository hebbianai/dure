// What became of a message for one agent it was for (#2651, "Slice 1
// contract", 4), as a personal workspace's host says it.
import { record, text } from "@/lib/team/client/wireReaders";
import type { TeamDelivery } from "@/lib/team/teamModel";

/** The host's words for a state. Keyed by them, so a Map. */
const STATES: ReadonlyMap<string, TeamDelivery["state"]> = new Map([
	["pending", "waiting"],
	["held", "waiting"],
	["taken", "taken"],
	["refused", "undelivered"],
	["dropped", "undelivered"],
	["cancelled", "undelivered"],
]);

/** A state this build has no word for says nothing. */
export function readDelivery(value: unknown): TeamDelivery | undefined {
	const doc = record(value);
	const state = text(doc?.state) ? STATES.get(doc.state) : undefined;
	if (!doc || !text(doc.agent) || !state) return undefined;
	return { agent: doc.agent, state, ...(text(doc.reason) ? { reason: doc.reason } : {}) };
}
