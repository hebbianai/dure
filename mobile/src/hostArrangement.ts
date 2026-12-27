/**
 * What the person gave a full Host's agent in a computer's sidebar: its pin
 * and its project (#2247). With the seat in that sidebar (`HubLayout`) and a
 * title they gave (`allSessions.ts`) they are all a computer lends the Host's
 * own row.
 *
 * They are lent only for the same session on the account the computer reached
 * the box as (`hostListing.ts`), and kept under that match (`heldRowKey`): an
 * entry here says the match was made, so the Host's row takes its seat by it
 * too. So the row stays where the person put it when the computer goes silent,
 * also over a launch, and what one computer said never reaches another's row.
 * What a computer lent goes with its pairing.
 *
 * Kept in localStorage and read from there each time, so Forget this phone
 * clears it (`phoneForget.ts`). No title is kept: one can come from the
 * conversation.
 */

import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import { heldRowKey } from "./hostAccounts";
import { type HostListing, type HostSources, hostListing } from "./hostListing";

export interface Arrangement extends Pick<SessionPresentation, "pinned" | "pinOrder" | "projectId" | "projectName"> {
	/** The computer that lent it, by its hub's id. */
	readonly from: string;
}

/** By the row's key on the Host's account. */
export type Arrangements = ReadonlyMap<string, Arrangement>;

type Sources = HostSources<{ readonly presentation?: SessionPresentation | null }>;

const STORAGE_KEY = "dure.hostArrangements.v1";

/** More agents than anyone keeps on their Hosts; the last arranged are kept. */
const MOST_KEPT = 512;

/**
 * What each row on a Host's account has from the computers' sidebars: of
 * several computers the first by hub id that says how it is arranged, as their
 * seats are merged (`mergeLayouts`), whichever answered first. Where none
 * says, what was kept of one that doesn't list the row now; else the match
 * alone, so a pin goes when its computer lists the row without one.
 */
export function arrangementsOf(
	sources: Sources & { readonly arranged?: Arrangements },
	hosts: HostListing = hostListing(sources),
): Arrangements {
	const said = new Map<string, Arrangement>();
	/** The computers that list each row, the first by hub id first. */
	const listing = new Map<string, string[]>();
	const computers = sources.hubs
		.filter((hub) => !hub.account)
		.sort((left, right) => left.hubId.localeCompare(right.hubId));
	for (const hub of computers) {
		for (const session of hub.sessions) {
			const holder = hosts.account(hub, session);
			if (!holder) continue;
			const key = heldRowKey(holder, session.session_id);
			listing.set(key, [...(listing.get(key) ?? []), hub.hubId]);
			if (!session.presentation) continue;
			const { pinned, pinOrder, projectId, projectName } = session.presentation;
			if (!said.has(key))
				said.set(key, {
					from: hub.hubId,
					...(pinned === undefined ? {} : { pinned }),
					...(pinOrder === undefined ? {} : { pinOrder }),
					...(projectId === undefined ? {} : { projectId }),
					...(projectName === undefined ? {} : { projectName }),
				});
		}
	}
	const all = new Map(sources.arranged ?? []);
	for (const [key, computers] of listing) {
		const kept = all.get(key);
		const now = said.get(key);
		if (now) all.set(key, now);
		else if (!kept || computers.includes(kept.from)) all.set(key, { from: computers[0] });
	}
	return all;
}

/** What was kept, without anything malformed. */
function readKept(raw: string | null): Arrangements {
	const kept = new Map<string, Arrangement>();
	let entries: unknown;
	try {
		entries = JSON.parse(raw ?? "[]");
	} catch {
		return kept;
	}
	if (!Array.isArray(entries)) return kept;
	for (const entry of entries) {
		if (!Array.isArray(entry)) continue;
		const [key, value] = entry as unknown[];
		if (typeof key !== "string" || typeof value !== "object" || value === null) continue;
		const { from, pinned, pinOrder, projectId, projectName } = value as Record<string, unknown>;
		if (typeof from !== "string") continue;
		kept.set(key, {
			from,
			...(typeof pinned === "boolean" ? { pinned } : {}),
			...(typeof pinOrder === "number" && Number.isSafeInteger(pinOrder) && pinOrder >= 0 ? { pinOrder } : {}),
			...(typeof projectId === "string" ? { projectId } : {}),
			...(typeof projectName === "string" ? { projectName } : {}),
		});
	}
	return kept;
}

/** The arrangements this phone keeps in `storage`. */
export function createHostArrangements(
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
): {
	current(): Arrangements;
	/** Keep what the rows have now, of the computers still paired. */
	keep(arranged: Arrangements, paired: readonly { readonly id: string }[]): void;
} {
	let parsed: { readonly raw: string | null; readonly kept: Arrangements } | undefined;
	const current = (): Arrangements => {
		let raw: string | null = null;
		try {
			raw = storage.getItem(STORAGE_KEY);
		} catch {
			// Storage refuses: nothing is kept over a launch.
		}
		if (parsed?.raw !== raw || !parsed) parsed = { raw, kept: readKept(raw) };
		return parsed.kept;
	};
	return {
		current,
		keep(arranged, paired) {
			const ids = new Set(paired.map((hub) => hub.id));
			const kept = [...current()];
			const next = new Map(kept);
			for (const [key, arrangement] of arranged) {
				if (JSON.stringify(next.get(key)) === JSON.stringify(arrangement)) continue;
				next.delete(key);
				next.set(key, arrangement);
			}
			for (const [key, { from }] of next)
				if (!arranged.has(key) || !ids.has(from)) next.delete(key);
			const entries = [...next].slice(-MOST_KEPT);
			if (JSON.stringify(entries) === JSON.stringify(kept)) return;
			try {
				storage.setItem(STORAGE_KEY, JSON.stringify(entries));
			} catch {
				// As above.
			}
		},
	};
}
