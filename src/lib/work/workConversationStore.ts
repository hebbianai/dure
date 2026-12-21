// Which conversations the new Work screen (#2651) shows, in this window.
import { create } from "zustand";
import {
	NONE_OPEN,
	type OpenConversations,
	withClosed,
	withOpenedBeside,
	withShown,
} from "@/lib/work/openConversations";

/** Rows of the list by their keys: the open ones side by side, and the
 * selected one, which a click on a row replaces. None chosen shows the
 * first. */
interface WorkConversationSelection extends OpenConversations {
	/** Everything shows, not only what waits and a few more. */
	all: boolean;
	/** What the person searches the list for; null while search is closed. */
	query: string | null;
	/** The row dragged out of this window's list; null while none is. */
	dragged: string | null;
	select(key: string): void;
	/** Opens `key` beside the open ones: before the one at `at`, at the
	 * right end without it. */
	openBeside(key: string, at?: number): void;
	close(key: string): void;
	/** A row's drag starts with its key and ends with null. */
	drag(key: string | null): void;
	showAll(): void;
	/** Searches for `query`; null closes search. */
	search(query: string | null): void;
}

export const useWorkConversationStore = create<WorkConversationSelection>()((set) => ({
	...NONE_OPEN,
	all: false,
	query: null,
	dragged: null,
	select: (key) => set((state) => withShown(state, key)),
	openBeside: (key, at) => set((state) => withOpenedBeside(state, key, at)),
	close: (key) => set((state) => withClosed(state, key)),
	drag: (dragged) => set({ dragged }),
	showAll: () => set({ all: true }),
	search: (query) => set({ query }),
}));
