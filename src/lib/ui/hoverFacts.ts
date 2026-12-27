/** One fact a hover lists: what it is and, beside it, what it says. */
export interface HoverFact {
	readonly id: string;
	readonly label: string;
	/** The label holds a code, which wraps only between its parts. */
	readonly code?: boolean;
	/** Quiet words between the label and the value, such as when a limit
	 * resets. */
	readonly detail?: string;
	readonly value?: string;
	/** A share from 0 to 100, drawn as a thin bar under the row; `reached`
	 * says it is used up. */
	readonly share?: { readonly pct: number; readonly reached: boolean };
}

/** Facts that belong together, under a small heading when they have a name. */
export interface HoverFactGroup {
	readonly name?: string;
	readonly facts: readonly HoverFact[];
}
