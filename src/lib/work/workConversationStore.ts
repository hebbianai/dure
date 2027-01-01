// Which conversations the new Work screen (#2651) shows, in this window.
import { create } from "zustand";
import {
	hasRoomBeside,
	NONE_OPEN,
	type OpenConversations,
	withClosed,
	withOpenedBeside,
	withReplaced,
	withShown,
} from "@/lib/work/openConversations";

/** A conversation by where its backend keeps it: its workspace's
 * organization and its id there. */
export interface WorkConversationPlace {
	organization: string;
	conversation: string;
}

/** A reply can also be requested by an agent's row key, even before
 * there is a conversation on the backend. */
type ComposerTarget = WorkConversationPlace | string;

/** A conversation asked for by place, as a click on an agent's alert asks
 * (#3105). */
export interface WorkOpening extends WorkConversationPlace {
	/** Asked just now: a list read before may not have it yet, also where it
	 * reads as done, so it is waited for while it reads again. */
	fresh: boolean;
}

/** How long an opening is fresh: longer than a backend takes to read the
 * list again once Work shows, or an agent's state after the app starts. */
const OPENING_FRESH_MS = 10_000;

let answerWait: ReturnType<typeof setTimeout> | undefined;

/** The open ones of the window's state, for what changes them. */
const pickOpen = ({ columns, selected }: OpenConversations): OpenConversations => ({ columns, selected });

/** A found message the person opened (#3270). */
export interface WorkOpenedMatch {
	/** The row it opened. */
	row: string;
	/** Its conversation, as a direct conversation's key. */
	conversation: string;
	seq: number;
}

/** What is open now; an answer asked for and an opened match end once another
 * one is selected. */
const nowOpen = (state: { answerAsked: string | null; match: WorkOpenedMatch | null; compose: ComposerTarget | null }, open: OpenConversations) => ({
	...open,
	compose: typeof state.compose === "string" && state.compose !== open.selected ? null : state.compose,
	match: state.match?.row === open.selected ? state.match : null,
	answerAsked: state.answerAsked === open.selected ? state.answerAsked : null,
});

/** Rows of the list by their keys: the open ones side by side, and the
 * selected one, which a click on a row replaces. None chosen shows the
 * first. */
interface WorkConversationSelection extends OpenConversations {
	/** Request IDs selected in Work, including decisions made while open. */
	appRequests: readonly string[];
	showAppRequests(ids: readonly string[]): void;
	leaveAppRequests(): void;
	/** Until the list shows it, or was read without it. */
	opening: WorkOpening | null;
	/** Everything shows, not only what waits and a few more. */
	all: boolean;
	/** What the person searches the list for; null while search is closed. */
	query: string | null;
	/** The found message that shows as picked. */
	match: WorkOpenedMatch | null;
	/** Selects the row of `match`, which shows as picked. */
	selectMatch(match: WorkOpenedMatch): void;
	/** The row itself was picked, not a message in it. */
	leaveMatch(): void;
	/** Only an explicit reply action asks the newly mounted composer for focus. */
	compose: ComposerTarget | null;
	/** The row opened from outside Work to answer its agent (#4173): its column
	 * shows the agent's own terminal, once, where only that takes the answer.
	 * Kept a moment for an agent whose state is not read yet. */
	answerAsked: string | null;
	/** The column of `key` took what was asked. */
	answerTaken(key: string): void;
	requestComposer(place: ComposerTarget): void;
	composerFocused(place: ComposerTarget): void;
	/** The row dragged out of this window's list; null while none is. */
	dragged: string | null;
	/** How many conversations the main area has room for side by side
	 * (`roomFor`); no limit until it is laid out. */
	room: number;
	select(key: string): void;
	/** Selects `key` to answer its agent. */
	selectToAnswer(key: string): void;
	open(place: WorkConversationPlace): void;
	/** Shows `by` where `key` is open, if it still is. */
	replace(key: string, by: string): void;
	/** Opens `key` beside the open ones: before the one at `at`, at the
	 * right end without it. Nothing opens where there is no room for one
	 * more. */
	openBeside(key: string, at?: number): void;
	/** The main area has room for `room` conversations. */
	fits(room: number): void;
	close(key: string): void;
	/** A row's drag starts with its key and ends with null. */
	drag(key: string | null): void;
	showAll(): void;
	/** Searches for `query`; null closes search. */
	search(query: string | null): void;
}

export const useWorkConversationStore = create<WorkConversationSelection>()((set, get) => ({
	...NONE_OPEN,
	appRequests: [],
	showAppRequests: (ids) => set({ ...NONE_OPEN, opening: null, match: null, answerAsked: null, appRequests: ids }),
	leaveAppRequests: () => { if (get().appRequests.length) set({ appRequests: [] }); },
	opening: null,
	all: false,
	query: null,
	match: null,
	selectMatch: (match) => {
		get().select(match.row);
		set({ match });
	},
	leaveMatch: () => set({ match: null }),
	compose: null,
	answerAsked: null,
	answerTaken: (key) => {
		if (get().answerAsked === key) set({ answerAsked: null });
	},
	requestComposer: (compose) => {
		if (typeof compose === "string") get().select(compose);
		set({ compose });
	},
	composerFocused: (place) => {
		const current = get().compose;
		if (typeof place === "string" || typeof current === "string") {
			if (current === place) set({ compose: null });
		} else if (current?.organization === place.organization && current.conversation === place.conversation) {
			set({ compose: null });
		}
	},
	dragged: null,
	room: Number.POSITIVE_INFINITY,
	// What the person picks comes before what an alert asked for.
	select: (key) =>
		set((state) => ({
			...nowOpen(state, withShown(pickOpen(state), key)),
			appRequests: [],
			opening: null,
		})),
	selectToAnswer: (key) => {
		get().select(key);
		set({ answerAsked: key });
		clearTimeout(answerWait);
		// Later, a terminal that comes up would take the keyboard from whatever
		// the person does by then.
		answerWait = setTimeout(() => get().answerTaken(key), OPENING_FRESH_MS);
	},
	open: ({ organization, conversation }) => {
		const opening = { organization, conversation, fresh: true };
		set({ opening, answerAsked: null, match: null, appRequests: [] });
		setTimeout(() => {
			if (get().opening === opening) set({ opening: { ...opening, fresh: false } });
		}, OPENING_FRESH_MS);
	},
	replace: (key, by) =>
		set((state) => ({
			...withReplaced(pickOpen(state), key, by),
			match: state.match?.row === key ? null : state.match,
		})),
	openBeside: (key, at) =>
		set((state) =>
			hasRoomBeside(pickOpen(state), key, state.room)
				? { ...nowOpen(state, withOpenedBeside(pickOpen(state), key, at)), opening: null, appRequests: [] }
				: state,
		),
	fits: (room) => set({ room }),
	close: (key) => set((state) => nowOpen(state, withClosed(pickOpen(state), key))),
	drag: (dragged) => set({ dragged }),
	showAll: () => set({ all: true }),
	search: (query) => set({ query }),
}));
