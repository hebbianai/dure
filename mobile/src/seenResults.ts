/**
 * The results home's Has a result section no longer shows (#1958): an
 * agent's results the person saw with its screen up on this phone, or
 * dismissed. Both are one fact for the section: the person is done with that
 * agent's results up to a moment.
 *
 * What the person read on the computer reaches this phone as its backend's
 * read mark (`HomeRow.read`), which clears a card on its own. What they see
 * here is told to a computer that takes marks (`sharedReadMarks.ts`), and
 * there the mark alone decides, in turns, never by this record's times
 * (#2056). This record decides for the computers that take none, and for a
 * count nobody has marked yet.
 *
 * # Up to when
 *
 * A result is dated by when its turn ended (`activityAt`, the computer's
 * clock), as the section already dates it. The record holds, per agent, the
 * moment the person was last done with it. A dismissed card records its
 * result's turn. An agent's screen records the phone's time while it is up
 * and shown, and when the person leaves it or the phone hides the app, so a
 * result that lands while they watch counts, though the phone reads no
 * catalog meanwhile. One that lands while the app is hidden counts only once
 * the screen has stayed up for [`SHOWN_SETTLE_MS`] after the app shows again:
 * a screen the app only passes through, on its way to an alert's agent, shows
 * the person nothing. The agent's next turn ends after that moment and brings
 * a card back. For a screen, that takes the phone's and the computer's clocks
 * to agree: a skew moves which results count as watched by as much.
 *
 * The record lives in localStorage and is read from there each time, so it
 * holds across launches and Forget this phone clears it (`phoneForget.ts`).
 * Moments older than the section's window are dropped: they hide nothing.
 */

import { queueKey } from "./chatQueue";
import {
	dismissedAtKey,
	dismissedTurnKey,
	type FinishedCard,
	RECENTLY_FINISHED_WINDOW_MS,
	type SeenResults,
	seenResult,
} from "./homeProjection";

const STORAGE_KEY = "dure.homeSeenResults.v1";

/** How long an agent's screen stays up after the app shows again before what
 * it shows counts as seen. An open the person makes counts at once. */
export const SHOWN_SETTLE_MS = 2_000;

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

/** An agent's key where it is not its conversation's: one on a full Host's
 * account (`heldAgentKey`), by the hub and session its screen came from. */
type HeldAgent = (hubId: string, sessionId: string) => string | undefined;

/** The card key (`FinishedCard.key`) of the agent `screen` shows, if it
 * shows one from a computer: a server's session has no card. */
export function agentOnScreen(
	screen: AgentScreen,
	heldAgent: HeldAgent = () => undefined,
): string | undefined {
	const { source, session } = screen;
	if (screen.kind !== "terminal" && screen.kind !== "agent-chat")
		return undefined;
	if (source?.kind !== "hub" || source.boxId === undefined || !session)
		return undefined;
	return (
		heldAgent(source.id, session.session_id) ??
		queueKey(
			source.id,
			source.boxId,
			session.workspace_id,
			session.session_id,
		)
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
	 * Leaving an agent's screen sees them up to that moment too, and so does
	 * `opening` another session, before that one's screen comes up. */
	look(screen: AgentScreen, opening?: string): void;
	/** The person dismissed the card: its result is seen. */
	dismiss(card: FinishedCard): void;
	/** Stops following `page`. */
	dispose(): void;
}

/** The record this phone keeps in `storage`, following whether `page` is
 * shown. `onSee` hears each agent whose results the person saw or dismissed,
 * by card key, so its computer can be told (`sharedReadMarks.ts`). `heldAgent`
 * names the agents on a full Host's account. */
export function createSeenResults(
	storage: Pick<Storage, "getItem" | "setItem"> = localStorage,
	now: () => number = Date.now,
	page: Pick<
		Document,
		"visibilityState" | "addEventListener" | "removeEventListener"
	> = document,
	onSee: (key: string) => void = () => undefined,
	heldAgent?: HeldAgent,
): SeenResultsRecord {
	/** The agent whose screen was up at the last look. */
	let watching: string | undefined;
	let shown = page.visibilityState !== "hidden";
	/** When the app showed again with that screen already up, until the
	 * screen has stayed up for `SHOWN_SETTLE_MS`. */
	let showedAt: number | undefined;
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
	const keep = (key: string, at: number) => {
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
	const see = (key: string, at: number) => {
		onSee(key);
		keep(key, at);
	};
	/** The agent on screen is seen up to now, while the app is shown and
	 * has settled on it. */
	const watch = () => {
		if (!shown || watching === undefined) return;
		if (showedAt !== undefined && now() - showedAt < SHOWN_SETTLE_MS) return;
		showedAt = undefined;
		see(watching, now());
	};
	// Hidden, the app shows nothing: the agent on screen is seen up to the
	// moment it hid, and again once it has stayed up after the app shows.
	const visibility = () => {
		watch();
		shown = page.visibilityState !== "hidden";
		showedAt = shown ? now() : undefined;
	};
	page.addEventListener("visibilitychange", visibility);
	return {
		current: read,
		look(screen, opening) {
			const next =
				opening === undefined || opening === screen.session?.session_id
					? agentOnScreen(screen, heldAgent)
					: undefined;
			if (next !== watching) {
				watch();
				showedAt = undefined;
			}
			watching = next;
			watch();
		},
		dismiss(card) {
			const { activityAt, read } = card.view;
			if (activityAt === undefined) return;
			if (!read) {
				see(card.key, activityAt);
				return;
			}
			// By its turn, where its backend counts them (`seenHere`).
			onSee(card.key);
			keep(dismissedTurnKey(card.key, read), now());
			keep(dismissedAtKey(card.key), activityAt);
		},
		dispose() {
			page.removeEventListener("visibilitychange", visibility);
		},
	};
}
