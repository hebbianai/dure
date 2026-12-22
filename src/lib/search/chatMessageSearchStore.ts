import { create } from "zustand";
import type { NativeSearchItem } from "@/lib/search/nativeSearch";

type ChatMessageUnsearchedReason =
	| "unreachable"
	| "unsupported"
	| "no_backend"
	| "terminal_only"
	| "incomplete_history"
	| "inaccessible";

export interface ChatMessageUnsearchedNotice {
	readonly id: string;
	readonly label: string;
	readonly reason: ChatMessageUnsearchedReason;
	/** Count of conversations or agents covered by a grouped notice (e.g.
	 * terminal-only histories or incomplete seeded histories). */
	readonly count?: number;
}

interface SavedChatMessageSearch {
	readonly query: string;
	readonly selectedItemId: string;
	readonly selectedIndex: number;
	readonly scrollTop: number;
	readonly messageItems: readonly NativeSearchItem[];
	readonly unsearched: readonly ChatMessageUnsearchedNotice[];
	readonly accountScopeKey: string;
}

interface ChatMessageSearchStoreState {
	saved: SavedChatMessageSearch | null;
	save(snapshot: SavedChatMessageSearch): void;
	clear(): void;
	/** Clears any saved search results from a previous account scope so results
	 * never bleed across accounts. */
	reconcileAccountScope(accountScopeKey: string): void;
}

export const useChatMessageSearchStore = create<ChatMessageSearchStoreState>(
	(set) => ({
		saved: null,
		save: (saved) => set({ saved }),
		clear: () => set({ saved: null }),
		reconcileAccountScope: (accountScopeKey) =>
			set((state) =>
				state.saved && state.saved.accountScopeKey !== accountScopeKey
					? { saved: null }
					: state,
			),
	}),
);
