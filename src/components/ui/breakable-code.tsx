import { Fragment } from "react";

/** A code, or a line with one, that wraps inside it only after ":", "_" or
 * ".". A copy keeps it whole. */
export function BreakableCode({ children }: { children: string }) {
	return children.split(/(?<=[:_.])/).map((part, at) => (
		// The parts never move: their place is their identity.
		<Fragment key={at}>
			{at > 0 && <wbr />}
			{part}
		</Fragment>
	));
}
