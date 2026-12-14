/**
 * The results home's Has a result section no longer shows (#1958): an
 * agent's result the person opened that agent after, on this phone, or
 * dismissed. Both are one fact for the section: the person is done with that
 * result.
 *
 * The desktop keeps what was looked at in each window's memory and sends none
 * of it in the catalog, so this phone keeps its own record, and opening the
 * agent on the desktop does not clear a card here.
 *
 * A result is named by its turn: when its agent was last active, as the
 * computer dates the row (`activityAt`). The agent's next finished turn ends
 * later and brings a card back; nothing about the same turn does, such as a
 * restart. The record is kept across launches, so a dismissed card stays
 * gone, but only for the section's own window: an older one hides nothing.
 * Forgetting the phone clears it with the rest of localStorage
 * (`phoneForget.ts`).
 */

import type { HubSessions } from "./allSessions";
import { queueKey } from "./chatQueue";
import {
	type FinishedCard,
	RECENTLY_FINISHED_WINDOW_MS,
	type SeenResults,
	seenResult,
} from "./homeProjection";

const STORAGE_KEY = "dure.homeSeenResults.v1";

/**
 * A screen as this file reads it (`app.ts`): an agent's terminal or a
 * chat-owned agent's chat names its computer and session. A screen opened
 * over one, such as its changes, shows something else.
 */
export interface AgentScreen {
	readonly kind: string;
	readonly source?: {
		readonly kind: string;
		readonly id: string;
		readonly boxId?: string;
	};
	readonly session?: {
		readonly session_id: string;
		readonly workspace_id: string;
	};
}

/**
 * The result the agent on `screen` shows now, as its computer lists it: its
 * card key and turn. Absent on any other screen, for a server's session (its
 * results are not in the section) and for a row its computer dates nothing for.
 */
export function resultOnScreen(
	screen: AgentScreen,
	hubs: Readonly<Record<string, HubSessions>>,
): { readonly key: string; readonly turnAt: number } | undefined {
	const { source, session } = screen;
	if (screen.kind !== "terminal" && screen.kind !== "agent-chat")
		return undefined;
	if (source?.kind !== "hub" || source.boxId === undefined || !session)
		return undefined;
	const hub = hubs[source.id];
	const listed = hub?.reachable
		? hub.sessions.find(
				(row) =>
					row.session_id === session.session_id &&
					row.box_id === source.boxId &&
					row.workspace_id === session.workspace_id,
			)
		: undefined;
	const turnAt = listed?.presentation?.activityAt;
	return turnAt === undefined
		? undefined
		: {
				key: queueKey(
					source.id,
					source.boxId,
					session.workspace_id,
					session.session_id,
				),
				turnAt,
			};
}

/** What was kept, without anything malformed or older than `sinceMs`. */
function readSeen(raw: string | null, sinceMs: number): SeenResults {
	const seen = new Map<string, number>();
	let entries: unknown;
	try {
		entries = JSON.parse(raw ?? "[]");
	} catch {
		return seen;
	}
	if (!Array.isArray(entries)) return seen;
	for (const entry of entries) {
		if (!Array.isArray(entry)) continue;
		const [key, turnAt] = entry as unknown[];
		if (
			typeof key === "string" &&
			typeof turnAt === "number" &&
			turnAt >= sinceMs
		)
			seen.set(key, turnAt);
	}
	return seen;
}

export interface SeenResultsRecord {
	current(): SeenResults;
	/** The person has `screen` up: the result its agent shows now is seen,
	 * including one that arrives while they watch. */
	look(screen: AgentScreen, hubs: Readonly<Record<string, HubSessions>>): void;
	/** The person dismissed the card: its result is seen. */
	dismiss(card: FinishedCard): void;
}

/** The record this phone keeps in `storage`, read once now. */
export function createSeenResults(
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
	now: () => number = Date.now,
): SeenResultsRecord {
	const since = () => now() - RECENTLY_FINISHED_WINDOW_MS;
	let seen: SeenResults = new Map();
	try {
		seen = readSeen(storage.getItem(STORAGE_KEY), since());
	} catch {
		// A blocked store keeps nothing: the record lives for this run.
	}
	const see = (key: string, turnAt: number) => {
		const cutoff = since();
		if (turnAt < cutoff || seenResult(seen, key, turnAt)) return;
		seen = new Map([...seen].filter(([, at]) => at >= cutoff)).set(key, turnAt);
		try {
			storage.setItem(STORAGE_KEY, JSON.stringify([...seen]));
		} catch {
			// As above: the record still holds for this run.
		}
	};
	return {
		current: () => seen,
		look(screen, hubs) {
			const shown = resultOnScreen(screen, hubs);
			if (shown) see(shown.key, shown.turnAt);
		},
		dismiss(card) {
			if (card.view.activityAt !== undefined)
				see(card.key, card.view.activityAt);
		},
	};
}
