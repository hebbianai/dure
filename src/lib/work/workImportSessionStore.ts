import { create } from "zustand";

interface WorkImportSessionState {
	readonly open: boolean;
	/** Optional initial search filter (for example a held conversation ID). */
	readonly initialQuery: string;
	/** Increments on each open request so repeated opens with the same query
	 * still reset search state and refresh provider history. */
	readonly nonce: number;
	openDialog: (options?: { readonly query?: string }) => void;
	closeDialog: () => void;
}

/** Modal state for Work's past CLI session importer dialog (#4620). */
export const useWorkImportSessionStore = create<WorkImportSessionState>(
	(set) => ({
		open: false,
		initialQuery: "",
		nonce: 0,
		openDialog: (options) =>
			set((state) => ({
				open: true,
				initialQuery: options?.query ?? "",
				nonce: state.nonce + 1,
			})),
		closeDialog: () => set({ open: false, initialQuery: "" }),
	}),
);
