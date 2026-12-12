// Conversations the host tells of as another place than this app holds
// them as: what the view says of each, and whether the person may write
// there before they said so. This window remembers them: a host that goes
// back to the truth does not open a composer it closed.
import type { ConversationId, TeamConversation, TeamPlaceNotice } from "@/lib/team/teamModel";

/** One conversation in conflict, as a check found it. `told` is how the
 * host tells of it now, only ever compared; a check that knows just that
 * there is a conflict leaves it out. */
export interface FoundPlaceConflict {
	id: ConversationId;
	told?: string;
}

interface PlaceConflict {
	told?: string;
	/** The host tells of it so now, as far as this app has heard. */
	now: boolean;
	/** The person chose to write there anyway, knowing what `told` says. */
	writing: boolean;
}

export type PlaceConflicts = ReadonlyMap<ConversationId, PlaceConflict>;

/** `found` added to what is held. The host telling something else than the
 * person was told, or again after it had gone back, asks them anew. */
export function withPlaceConflicts(held: PlaceConflicts, found: readonly FoundPlaceConflict[]): PlaceConflicts {
	let next: Map<ConversationId, PlaceConflict> | undefined;
	for (const { id, told } of found) {
		const known = (next ?? held).get(id);
		const same = known?.now && (told === undefined || told === known.told);
		if (same) continue;
		next ??= new Map(held);
		next.set(id, { told: told ?? known?.told, now: true, writing: false });
	}
	return next ?? held;
}

/** What is held after a whole list of the conversations was read, with the
 * ones it `found`: the host tells of every other as it was. */
export function afterWholeList(held: PlaceConflicts, found: readonly FoundPlaceConflict[]): PlaceConflicts {
	const still = new Set(found.map(({ id }) => id));
	const gone = [...held].filter(([id, conflict]) => conflict.now && !still.has(id));
	const known: PlaceConflicts = gone.length
		? new Map([...held, ...gone.map(([id, conflict]) => [id, { ...conflict, now: false }] as const)])
		: held;
	return withPlaceConflicts(known, found);
}

/** The person writes in `conversation` anyway. */
export function writingAnyway(held: PlaceConflicts, conversation: ConversationId): PlaceConflicts {
	const known = held.get(conversation);
	return known && !known.writing ? new Map(held).set(conversation, { ...known, writing: true }) : held;
}

/** What the conversation says of it. What is written in a private channel
 * or a direct conversation is for someone: its composer is closed until the
 * person writes anyway. In an open channel it never was, so a line says
 * what the host tells, for as long as it does. */
export function placeNotice(
	place: Pick<TeamConversation, "kind" | "visibility">,
	conflict: PlaceConflict | undefined,
): TeamPlaceNotice | undefined {
	if (!conflict) return undefined;
	const forSomeone = place.kind === "dm" || place.visibility === "private";
	if (forSomeone && !conflict.writing) return "closed";
	return conflict.now ? "told" : undefined;
}

/** The conversations nothing is sent to before the person says so: the
 * closed ones, and any not listed, since this app can't say what they were. */
export function closedPlaces(
	held: PlaceConflicts,
	listed: ReadonlyMap<ConversationId, { conversation: Parameters<typeof placeNotice>[0] }>,
): ConversationId[] {
	return [...held].flatMap(([id, conflict]) => {
		const place = listed.get(id)?.conversation;
		const closed = place ? placeNotice(place, conflict) === "closed" : !conflict.writing;
		return closed ? [id] : [];
	});
}
