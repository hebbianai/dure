/**
 * Where what agents say to the person is kept (#2824): on a paired computer's own
 * backend, or on a server's that the computer reaches while Dure is open there.
 * Each place is a source of the list of its own, named by the ID made here. The
 * computer asks a server for this phone; only the commands take the ID apart.
 */

import type { HubSessions } from "./allSessions";
import type { HeldAccounts, Holder, RunsOn } from "./hostAccounts";
import { OWN_BOX } from "./hostListing";

export interface Place {
	readonly id: string;
	/** The paired computer it is asked through. */
	readonly hubId: string;
	readonly label: string;
}

/** The ID of the place on `boxId`, as `hubId` reaches it: the computer's own
 *  ID for its own box, which is what this phone kept of it before servers. */
export function placeId(hubId: string, boxId: string): string {
	return boxId === OWN_BOX ? hubId : JSON.stringify([hubId, boxId]);
}

/** A session's route can differ from the place keeping its messages. Listed
 * rows already carry their account. A transcript has only the original route,
 * so look up its holder in the current pairing list. */
export function agentPlace(
	source: { kind: "ssh"; holder?: Holder } | {
		kind: "hub";
		hubId: string;
		session: RunsOn & { box_id: string };
		account?: Holder;
		holder?: Holder;
	},
	held?: HeldAccounts,
): string {
	if (source.kind === "ssh") return source.holder?.hubId ?? "";
	const { hubId, session } = source;
	const box = session.runs_on ?? session.box_id;
	const holder = source.account ?? source.holder ?? held?.hubs.get(hubId) ?? held?.boxes.get(hubId)?.get(box);
	return holder?.hubId ?? placeId(hubId, box);
}

/** The computer a place is asked through, and the box that keeps it. */
export function placeOf(id: string): { readonly hubId: string; readonly boxId: string } {
	if (id.startsWith("[")) {
		try {
			const named: unknown = JSON.parse(id);
			if (Array.isArray(named) && named.length === 2 && named.every((part) => typeof part === "string"))
				return { hubId: named[0], boxId: named[1] };
		} catch {
			// A computer's own ID: no computer's starts so, though.
		}
	}
	return { hubId: id, boxId: OWN_BOX };
}

/** Whether the place is a server's, not its computer's own. */
export const isServer = (id: string): boolean => placeOf(id).boxId !== OWN_BOX;

/**
 * The places of these paired computers: each computer's own, then each server
 * it lists. A full Host's own hub lists no other's, and a server that a paired
 * Host's hub speaks for is that hub's own place (`heldAccounts`).
 */
export function personalPlaces(
	paired: readonly { readonly id: string; readonly label: string }[],
	listed: Readonly<Record<string, HubSessions>>,
	held: HeldAccounts["boxes"],
): readonly Place[] {
	return paired.flatMap(({ id, label }): Place[] => {
		const hub = listed[id];
		const boxes = hub && !hub.account ? (hub.boxes ?? []) : [];
		const servers = boxes
			.filter((box) => box.box_id !== OWN_BOX && !held.get(id)?.has(box.box_id))
			.map((box) => ({ id: placeId(id, box.box_id), hubId: id, label: serverName(hub, box.box_id) }));
		return [{ id, hubId: id, label }, ...servers];
	});
}

/** The server's name as the computer's rows give it, or its ID. */
function serverName(hub: HubSessions | undefined, boxId: string): string {
	const named = hub?.sessions.find((session) => session.box_id === boxId && session.box_label.trim() !== "");
	return named?.box_label.trim() ?? boxId;
}
