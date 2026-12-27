import { useEffect } from "react";

const held = new Set<object>();

/** Says that a box holds words the person wrote and has not sent, for as long
 * as `has` is true, also while the box itself is off screen. An app restart
 * nobody pressed just now waits for them (`personIsWriting`). The shared
 * Textarea says it for itself; a one-line field that takes a message calls
 * this. */
export function useUnsentText(has: boolean): void {
	useEffect(() => {
		if (!has) return;
		const words = {};
		held.add(words);
		return () => {
			held.delete(words);
		};
	}, [has]);
}

export function hasUnsentText(): boolean {
	return held.size > 0;
}
