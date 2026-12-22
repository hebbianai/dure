import { type MouseEvent, type PointerEvent, useRef } from "react";
import { dropPressSelection, type PressedSelection, selectionAtPress } from "@/lib/ui/pressedSelection";

/** For an element with a right-click menu of its own over words a person can
 * select: words they selected keep the system's menu (#2965), and the word
 * macOS selects under the press itself is let go. Spread on the element. */
export function useRightClickSelection() {
	// What was selected when the button of a right-click went down.
	const pressed = useRef<PressedSelection>(undefined);
	return {
		onPointerDownCapture(event: PointerEvent) {
			pressed.current =
				event.button === 2 || event.ctrlKey
					? selectionAtPress(document.getSelection(), event.clientX, event.clientY)
					: undefined;
		},
		onContextMenuCapture(event: MouseEvent) {
			const before = pressed.current;
			pressed.current = undefined;
			if (before?.onWords) event.stopPropagation();
			else dropPressSelection(document.getSelection(), before);
		},
	};
}
