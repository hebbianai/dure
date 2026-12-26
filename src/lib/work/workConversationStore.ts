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

/** A conversation asked for by place, as a click on an agent's alert asks
 * (#3105). */
export interface WorkOpening extends WorkConversationPlace {
	/** Asked just now: a list read before may not have it yet, also where it
	 * reads as done, so it is waited for while it reads again. */
	fresh: boolean;
}

/** How long an opening is fresh: longer than a backend takes to read the
 * list again once Work shows. */
const OPENING_FRESH_MS = 10_000;

/** The open ones of the window's state, for what changes them. */
const pickOpen = ({ columns, selected }: OpenConversations): OpenConversations => ({ columns, selected });

/** Rows of the list by their keys: the open ones side by side, and the
 * selected one, which a click on a row replaces. None chosen shows the
 * first. */
interface WorkConversationSelection extends OpenConversations {
	/** Until the list shows it, or was read without it. */
	opening: WorkOpening | null;
	/** Everything shows, not only what waits and a few more. */
	all: boolean;
	/** What the person searches the list for; null while search is closed. */
	query: string | null;
	/** Only an explicit reply action asks the newly mounted composer for focus. */
	compose: WorkConversationPlace | null;
	requestComposer(place: WorkConversationPlace): void;
	composerFocused(place: WorkConversationPlace): void;
	/** The row dragged out of this window's list; null while none is. */
	dragged: string | null;
	/** How many conversations the main area has room for side by side
	 * (`roomFor`); no limit until it is laid out. */
	room: number;
	select(key: string): void;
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
	opening: null,
	all: false,
	query: null,
	compose: null,
	requestComposer: (compose) => set({ compose }),
	composerFocused: (place) => {
		const current = get().compose;
		if (current?.organization === place.organization && current.conversation === place.conversation) set({ compose: null });
	},
	dragged: null,
	room: Number.POSITIVE_INFINITY,
	// What the person picks comes before what an alert asked for.
	select: (key) => set((state) => ({ ...withShown(pickOpen(state), key), opening: null })),
	open: ({ organization, conversation }) => {
		const opening = { organization, conversation, fresh: true };
		set({ opening });
		setTimeout(() => {
			if (get().opening === opening) set({ opening: { ...opening, fresh: false } });
		}, OPENING_FRESH_MS);
	},
	replace: (key, by) => set((state) => withReplaced(pickOpen(state), key, by)),
	openBeside: (key, at) =>
		set((state) =>
			hasRoomBeside(pickOpen(state), key, state.room)
				? { ...withOpenedBeside(pickOpen(state), key, at), opening: null }
				: state,
		),
	fits: (room) => set({ room }),
	close: (key) => set((state) => withClosed(pickOpen(state), key)),
	drag: (dragged) => set({ dragged }),
	showAll: () => set({ all: true }),
	search: (query) => set({ query }),
}));
