// The web view's own right-click menu. On an empty place it holds little but
// Reload, which restarts the whole window's page, and on a link it has Open
// Link, which loads the link in place of the app. It stays closed on both
// (#2965) and opens for what it is good for: a text field, selected words and
// a picture. A menu of the app's own prevents the default as it opens, so
// this leaves it alone.

import { selectionAtPress } from "@/lib/ui/pressedSelection";
import { takesText } from "@/lib/ui/textEntry";

/** Whether a right-click on `element` opens a menu about what is there: a
 * text field or a loaded picture. A checkbox, or a part of an editor
 * nobody can type in, gets the page's menu instead, with Reload. */
function hasItsOwnMenu(element: Element): boolean {
	if (element.closest("img[src]")) return true;
	const entry = element.closest("input, textarea, [contenteditable]");
	return entry !== null && takesText(entry);
}

/** Closes the web view's menu where it would take the app's page away. A
 * surface that stops the event on its way up calls this itself. */
export function closeWebViewMenu(event: MouseEvent): void {
	const target = event.target;
	if (event.defaultPrevented || !(target instanceof Node)) return;
	const element = target instanceof Element ? target : target.parentElement;
	// Asked first: a right-click on a link selects its words on macOS, and a
	// picture in a link gets the link's menu.
	if (!element?.closest("a[href]")) {
		if (element && hasItsOwnMenu(element)) return;
		const selection = target.ownerDocument?.getSelection() ?? null;
		if (selectionAtPress(selection, event.clientX, event.clientY).onWords) return;
	}
	event.preventDefault();
}

/** Every window's rule. It listens last, after the app's own menus. */
export function installWebViewMenuRule(): void {
	window.addEventListener("contextmenu", closeWebViewMenu);
}
