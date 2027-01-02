/**
 * An agent's results the person saw with its screen up on this phone (#1958):
 * the person is done with that agent's results up to a moment.
 *
 * What they see here is told to a computer that takes marks
 * (`sharedReadMarks.ts`), and there the mark alone decides, in turns, never by
 * this record's times (#2056). This record keeps a computer from being told
 * twice.
 *
 * # Up to when
 *
 * A result is dated by when its turn ended (`activityAt`, the computer's
 * clock). The record holds, per agent, the moment the person was last done
 * with it. An agent's screen records the phone's time while it is up and
 * shown, and when the person leaves it or the phone hides the app, so a
 * result that lands while they watch counts, though the phone reads no
 * catalog meanwhile. One that lands while the app is hidden counts only once
 * the screen has stayed up for [`SHOWN_SETTLE_MS`] after the app shows again:
 * a screen the app only passes through, on its way to an alert's agent, shows
 * the person nothing. For a screen, that takes the phone's and the computer's
 * clocks to agree: a skew moves which results count as watched by as much.
 *
 * The record lives in localStorage and is read from there each time, so it
 * holds across launches and Forget this phone clears it (`phoneForget.ts`).
 * Moments older than [`SEEN_WINDOW_MS`] are dropped.
 */

import { queueKey } from "./chatQueue";
import { type SeenResults, seenResult } from "./homeProjection";

const STORAGE_KEY = "dure.homeSeenResults.v1";

/** How long a moment is kept: a day, past which no computer is told of it. */
export const SEEN_WINDOW_MS = 24 * 60 * 60 * 1000;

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

/** The key (`agentKey`) of the agent `screen` shows, if it shows one from a
 * computer: a server's session has none. */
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
	/** Stops following `page`. */
	dispose(): void;
}

/** The record this phone keeps in `storage`, following whether `page` is
 * shown. `onSee` hears each agent whose results the person saw, by its key,
 * so its computer can be told (`sharedReadMarks.ts`). `heldAgent`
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
	/** Timer for the one look once `SHOWN_SETTLE_MS` ends while shown. */
	let settleTimer: ReturnType<typeof setTimeout> | undefined;
	const clearSettle = () => {
		if (settleTimer === undefined) return;
		clearTimeout(settleTimer);
		settleTimer = undefined;
	};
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
					seen: readSeen(raw, now() - SEEN_WINDOW_MS),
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
		const cutoff = now() - SEEN_WINDOW_MS;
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
		clearSettle();
		showedAt = undefined;
		see(watching, now());
	};
	// Hidden, the app shows nothing: the agent on screen is seen up to the
	// moment it hid, and again once it has stayed up after the app shows.
	const visibility = () => {
		clearSettle();
		watch();
		shown = page.visibilityState !== "hidden";
		showedAt = shown ? now() : undefined;
		if (shown && watching !== undefined) {
			settleTimer = setTimeout(() => {
				settleTimer = undefined;
				showedAt = undefined;
				watch();
			}, SHOWN_SETTLE_MS);
		}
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
				clearSettle();
				watch();
				showedAt = undefined;
			}
			watching = next;
			watch();
		},
		dispose() {
			clearSettle();
			page.removeEventListener("visibilitychange", visibility);
		},
	};
}
