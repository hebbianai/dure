// What is selected where a right-click lands. Words the person selected
// keep the system's menu, with its Copy and Look Up; anywhere else the app's
// own menu opens. macOS selects the word under a right-click for the system's
// menu before the page hears of the click, so what was selected is read when
// the button goes down.

/** What was selected when the button went down. */
export interface PressedSelection {
	/** The press was on words the person had selected. */
	onWords: boolean;
	words: string;
}

export function selectionAtPress(selection: Selection | null, x: number, y: number): PressedSelection {
	if (!selection || selection.isCollapsed) return { onWords: false, words: "" };
	let onWords = false;
	for (let index = 0; index < selection.rangeCount && !onWords; index += 1) {
		for (const box of selection.getRangeAt(index).getClientRects()) {
			if (x >= box.left && x <= box.right && y >= box.top && y <= box.bottom) {
				onWords = true;
				break;
			}
		}
	}
	return { onWords, words: selection.toString() };
}

/** Takes away what the press itself selected, for a menu that isn't the
 * system's: the word stays marked otherwise. What the person selected
 * before, somewhere else, stays. */
export function dropPressSelection(selection: Selection | null, before: PressedSelection | undefined): void {
	if (!selection || selection.isCollapsed || !before) return;
	if (selection.toString() !== before.words) selection.removeAllRanges();
}
