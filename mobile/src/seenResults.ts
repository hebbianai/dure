/**
 * The results home's Has a result section no longer shows (#1958): an
 * agent's results the person saw with its screen up on this phone, or
 * dismissed. Both are one fact for the section: the person is done with that
 * agent's results up to a moment.
 *
 * The desktop keeps what was looked at in each window's memory and sends none
 * of it in the catalog, so this phone keeps its own record, and opening the
 * agent on the desktop does not clear a card here.
 *
 * # Up to when
 *
 * A result is dated by when its turn ended (`activityAt`, the computer's
 * clock), as the section already dates it. The record holds, per agent, the
 * moment the person was last done with it: the phone's time while the
 * agent's screen was up, and when they left it, so a result that lands while
 * they watch counts, though the phone reads no catalog meanwhile. A dismissed
 * card records its result's turn, or now when that is later. The agent's next
 * turn ends after that moment and brings a card back. Like the section's
 * window and its "3m ago", this takes the phone's and the computer's clocks
 * to agree.
 *
 * The record lives in localStorage and is read from there each time, so it
 * holds across launches and Forget this phone clears it (`phoneForget.ts`).
 * Moments older than the section's window are dropped: they hide nothing.
 */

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

/** The card key (`FinishedCard.key`) of the agent `screen` shows, if it
 * shows one from a computer: a server's session has no card. */
export function agentOnScreen(screen: AgentScreen): string | undefined {
	const { source, session } = screen;
	if (screen.kind !== "terminal" && screen.kind !== "agent-chat")
		return undefined;
	if (source?.kind !== "hub" || source.boxId === undefined || !session)
		return undefined;
	return queueKey(
		source.id,
		source.boxId,
		session.workspace_id,
		session.session_id,
	);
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
		const [key, at] = entry as unknown[];
		if (typeof key === "string" && typeof at === "number" && at >= sinceMs)
			seen.set(key, at);
	}
	return seen;
}

export interface SeenResultsRecord {
	current(): SeenResults;
	/** The person has `screen` up: its agent's results are seen up to now.
	 * Leaving an agent's screen sees them up to that moment too. */
	look(screen: AgentScreen): void;
	/** The person dismissed the card: its result is seen. */
	dismiss(card: FinishedCard): void;
}

/** The record this phone keeps in `storage`. */
export function createSeenResults(
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
	now: () => number = Date.now,
): SeenResultsRecord {
	/** The agent whose screen was up at the last look. */
	let watching: string | undefined;
	let parsed:
		| { readonly raw: string | null; readonly seen: SeenResults }
		| undefined;
	/** Held here instead once storage refuses: it lasts for this run. */
	let held: SeenResults | undefined;

	const read = (): SeenResults => {
		if (held) return held;
		try {
			const raw = storage.getItem(STORAGE_KEY);
			if (parsed?.raw !== raw)
				parsed = {
					raw,
					seen: readSeen(raw, now() - RECENTLY_FINISHED_WINDOW_MS),
				};
			return parsed.seen;
		} catch {
			held = new Map();
			return held;
		}
	};
	const see = (key: string, at: number) => {
		const seen = read();
		if (seenResult(seen, key, at)) return;
		const cutoff = now() - RECENTLY_FINISHED_WINDOW_MS;
		const next = new Map([...seen].filter(([, kept]) => kept >= cutoff)).set(
			key,
			at,
		);
		if (held) {
			held = next;
			return;
		}
		const raw = JSON.stringify([...next]);
		try {
			storage.setItem(STORAGE_KEY, raw);
			parsed = { raw, seen: next };
		} catch {
			held = next;
		}
	};
	return {
		current: read,
		look(screen) {
			const shown = agentOnScreen(screen);
			if (watching !== undefined && watching !== shown) see(watching, now());
			watching = shown;
			if (shown !== undefined) see(shown, now());
		},
		dismiss(card) {
			see(card.key, Math.max(card.view.activityAt ?? 0, now()));
		},
	};
}
