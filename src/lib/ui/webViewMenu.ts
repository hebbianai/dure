// The web view's own right-click menu. On an empty place it holds little but
// Reload, which restarts the whole window's page, so it stays closed there
// (#2965). It opens for what it is good for, where it has no Reload: a text
// field, selected words, a link and a picture. A menu of the app's own
// prevents the default as it opens, so this leaves it alone.

import { selectionAtPress } from "@/lib/ui/pressedSelection";
import { takesText } from "@/lib/ui/textEntry";

/** Whether a right-click on `element` opens a menu about what is there: a
 * text field, a link or a loaded picture. A checkbox, or a part of an editor
 * nobody can type in, gets the page's menu instead, with Reload. */
function hasItsOwnMenu(element: Element): boolean {
	if (element.closest("a[href], img[src]")) return true;
	const entry = element.closest("input, textarea, [contenteditable]");
	return entry !== null && takesText(entry);
}

/** Closes the web view's menu where it would offer Reload. A surface that
 * stops the event on its way up calls this itself. */
export function closeWebViewMenu(event: MouseEvent): void {
	const target = event.target;
	if (event.defaultPrevented || !(target instanceof Node)) return;
	const element = target instanceof Element ? target : target.parentElement;
	if (element && hasItsOwnMenu(element)) return;
	const selection = target.ownerDocument?.getSelection() ?? null;
	if (selectionAtPress(selection, event.clientX, event.clientY).onWords) return;
	event.preventDefault();
}

/** Every window's rule. It listens last, after the app's own menus. */
export function installWebViewMenuRule(): void {
	window.addEventListener("contextmenu", closeWebViewMenu);
}
