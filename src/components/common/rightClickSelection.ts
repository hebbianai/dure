import type { MouseEvent, PointerEvent } from "react";
import { dropPressSelection, type PressedSelection, selectionAtPress } from "@/lib/ui/pressedSelection";

/** What was selected when the button of the last right-click went down.
 * Elements inside each other share it: there is one press. */
let pressed: PressedSelection | undefined;

/** A menu opened from inside the element is drawn elsewhere, but its events
 * still go up through the element: they are not on its words. */
const isInside = (event: MouseEvent) =>
	event.target instanceof Node && event.currentTarget.contains(event.target);

/** For an element with a right-click menu of its own over words a person can
 * select: words they selected keep the system's menu (#2965), and the word
 * macOS selects under the press itself is let go. Spread on the element. */
export const rightClickSelection = {
	onPointerDownCapture(event: PointerEvent) {
		if (!isInside(event)) return;
		pressed =
			event.button === 2 || event.ctrlKey
				? selectionAtPress(document.getSelection(), event.clientX, event.clientY)
				: undefined;
	},
	// A menu opened by a key has no press, also after a Ctrl+click that opened
	// none (it does only on macOS).
	onKeyDownCapture() {
		pressed = undefined;
	},
	onContextMenuCapture(event: MouseEvent) {
		if (!isInside(event)) return;
		if (pressed?.onWords) event.stopPropagation();
		else dropPressSelection(document.getSelection(), pressed);
	},
};
