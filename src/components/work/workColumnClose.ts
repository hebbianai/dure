import { createContext, useContext } from "react";

/** How a conversation of the new Work screen (#2651) closes, for what stands
 * in it: a function while others are open beside it, null while it is the
 * only one, and undefined outside that screen. */
export const WorkColumnClose = createContext<(() => void) | null | undefined>(undefined);

export function useWorkColumnClose(): (() => void) | null | undefined {
	return useContext(WorkColumnClose);
}
