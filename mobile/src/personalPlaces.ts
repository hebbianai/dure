/**
 * Where what agents say to the person is kept (#2824): on a paired computer's own
 * backend, or on a server's that the computer reaches while Dure is open there.
 * Each place is a source of the list of its own, named by the ID made here. The
 * computer asks a server for this phone; only the commands take the ID apart.
 */

import type { HubSessions, ListingInput, UnifiedSource } from "./allSessions";
import { accountId, type HeldAccounts } from "./hostAccounts";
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

/** Match messages by the account the listing found, even when a different
 * computer supplied the session or identified its account. */
export function agentPlace(source: UnifiedSource): string {
	if (source.kind === "ssh") return source.holder?.hubId ?? "";
	const { account, hubId, session } = source;
	return account?.hubId ?? source.holder?.hubId ?? placeId(hubId, session.runs_on ?? session.box_id);
}

/** A pairing that can take a message now. The account's first pairing
 * may no longer answer after the Host was set up again. */
export function writablePlace(place: string, { hubs, held }: Pick<ListingInput, "hubs" | "held">): Place | undefined {
	const { hubId, boxId } = placeOf(place);
	const hub = hubs.find((hub) => hub.reachable && hub.personal && accountId(hub.hubId, held?.hubs) === hubId);
	return hub && { id: placeId(hub.hubId, boxId), hubId: hub.hubId, label: hub.hubLabel };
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
			.map((box) => ({ id: placeId(id, box.box_id), hubId: id, label: serverName(hub, box) }));
		return [{ id, hubId: id, label }, ...servers];
	});
}

/** The server's name as the computer's box or rows give it, or its ID. */
function serverName(
	hub: HubSessions | undefined,
	box: { readonly box_id: string; readonly box_label?: string },
): string {
	const boxLabel = box.box_label?.trim();
	if (boxLabel) return boxLabel;
	const named = hub?.sessions.find((session) => session.box_id === box.box_id && session.box_label.trim() !== "");
	return named?.box_label.trim() ?? box.box_id;
}
