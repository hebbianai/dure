// Which conversation the new Work screen (#2651) shows, in this window.
import { create } from "zustand";

interface WorkConversationSelection {
	/** A row of the list, by its key; none chosen shows the first. */
	selected: string | null;
	/** Everything shows, not only what waits and a few more. */
	all: boolean;
	/** What the person searches the list for; null while search is closed. */
	query: string | null;
	select(key: string): void;
	showAll(): void;
	/** Searches for `query`; null closes search. */
	search(query: string | null): void;
}

export const useWorkConversationStore = create<WorkConversationSelection>()((set) => ({
	selected: null,
	all: false,
	query: null,
	select: (selected) => set({ selected }),
	showAll: () => set({ all: true }),
	search: (query) => set({ query }),
}));
