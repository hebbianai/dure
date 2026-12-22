// The web view's own right-click menu. On an empty place it holds little but
// Reload, which restarts the whole window's page, so it stays closed there
// (#2965). It opens for what it is good for, where it has no Reload: a text
// field, selected words, a link and a picture. A menu of the app's own
// prevents the default as it opens, so this leaves it alone.

import { selectionAtPress } from "@/lib/ui/pressedSelection";

/** What the web view has a menu of its own for. An input without text, such
 * as a checkbox, gets the page's, with Reload. */
const HAS_ITS_OWN = [
	"textarea",
	"input:not([type='button'],[type='checkbox'],[type='color'],[type='file'],[type='image'],[type='radio'],[type='range'],[type='reset'],[type='submit'])",
	"[contenteditable]:not([contenteditable='false'])",
	"a[href]",
	"img",
].join(",");

/** Closes the web view's menu where it would offer Reload. A surface that
 * stops the event on its way up calls this itself. */
export function closeWebViewMenu(event: MouseEvent): void {
	const target = event.target;
	if (event.defaultPrevented || !(target instanceof Node)) return;
	const element = target instanceof Element ? target : target.parentElement;
	if (element?.closest(HAS_ITS_OWN)) return;
	const selection = target.ownerDocument?.getSelection() ?? null;
	if (selectionAtPress(selection, event.clientX, event.clientY).onWords) return;
	event.preventDefault();
}

/** Every window's rule. It listens last, after the app's own menus. */
export function installWebViewMenuRule(): void {
	window.addEventListener("contextmenu", closeWebViewMenu);
}
