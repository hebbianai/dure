import { useRef } from "react";
import { reuseStableRows } from "@/lib/ui/stableRows";

/** Keep the same rows while their flat fields agree. The previous render
 * only supplies candidates for reuse, even if React abandoned that render. */
export function useStableRows<T extends Record<string, unknown>>(
	rows: readonly T[],
): readonly T[] {
	const previous = useRef<readonly T[]>(undefined);
	const stable = reuseStableRows(previous.current, rows);
	previous.current = stable;
	return stable;
}
