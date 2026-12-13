/** Where a terminal's text stands while a message is docked below it: `lift`
 * is how far it is raised, so that its last line with text stays in view. */
export interface DockedTerminalLift {
	readonly lift: number;
	/** It stays with the last line, as a terminal does, until a person scrolls
	 * up, and again once they are back at the end. */
	readonly following: boolean;
}

/** The lift that shows the last line with text just above the message. Output
 * that is short enough to fit is not raised at all. */
function fullLift(textBottom: number, visibleHeight: number): number {
	return Math.max(0, textBottom - visibleHeight);
}

export function layOutDockedTerminal(
	current: DockedTerminalLift,
	textBottom: number,
	visibleHeight: number,
): DockedTerminalLift {
	const full = fullLift(textBottom, visibleHeight);
	const lift = current.following ? full : Math.min(current.lift, full);
	return { lift, following: lift === full };
}

/** The lift after a wheel turn, or undefined when there is nothing left to show
 * in that direction and the turn is the terminal's own. */
export function scrollDockedTerminal(
	current: DockedTerminalLift,
	deltaY: number,
	textBottom: number,
	visibleHeight: number,
): DockedTerminalLift | undefined {
	const full = fullLift(textBottom, visibleHeight);
	const lift = Math.min(full, Math.max(0, current.lift + deltaY));
	return lift === current.lift ? undefined : { lift, following: lift === full };
}
