// Which conversation the new Work screen (#2651) shows, in this window.
import { create } from "zustand";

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

interface WorkConversationSelection {
	/** A row of the list, by its key; none chosen shows the first. */
	selected: string | null;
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
	select(key: string): void;
	open(place: WorkConversationPlace): void;
	showAll(): void;
	/** Searches for `query`; null closes search. */
	search(query: string | null): void;
}

export const useWorkConversationStore = create<WorkConversationSelection>()((set, get) => ({
	selected: null,
	opening: null,
	all: false,
	query: null,
	compose: null,
	requestComposer: (compose) => set({ compose }),
	composerFocused: (place) => {
		const current = get().compose;
		if (current?.organization === place.organization && current.conversation === place.conversation) set({ compose: null });
	},
	select: (selected) => set({ selected, opening: null }),
	open: ({ organization, conversation }) => {
		const opening = { organization, conversation, fresh: true };
		set({ opening });
		setTimeout(() => {
			if (get().opening === opening) set({ opening: { ...opening, fresh: false } });
		}, OPENING_FRESH_MS);
	},
	showAll: () => set({ all: true }),
	search: (query) => set({ query }),
}));
