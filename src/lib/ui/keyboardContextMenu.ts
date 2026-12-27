// A context menu from the keyboard, the same on every platform: the Menu key
// and Shift+F10 open the menu of what has focus. A web view opens its own
// menu for them only on some platforms, and macOS has neither key's event.

interface MenuKey {
	readonly key: string;
	readonly shiftKey: boolean;
}

function isContextMenuKey(event: MenuKey): boolean {
	return event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey);
}

/** Dispatches a bubbling contextmenu event anchored to an element so a button
 * or keyboard trigger opens the exact same Radix ContextMenu as right-click. */
export function openContextMenuFromElement(element: HTMLElement): void {
	const box = element.getBoundingClientRect();
	element.dispatchEvent(
		new MouseEvent("contextmenu", {
			bubbles: true,
			cancelable: true,
			clientX: box.left + Math.min(16, box.width / 2),
			clientY: box.bottom - Math.min(4, box.height / 2),
		}),
	);
}

/** Opens the context menu of the focused element inside the one that hears
 * `event`, as a right-click on it would, when the key asks for it. The menu
 * opens at the element's lower left, where its words start. */
export function openContextMenuFromKey(event: {
	readonly key: string;
	readonly shiftKey: boolean;
	readonly target: EventTarget | null;
	preventDefault(): void;
}): void {
	if (!isContextMenuKey(event) || !(event.target instanceof HTMLElement)) return;
	// The web view's own menu for the key, where it has one, stays closed.
	event.preventDefault();
	openContextMenuFromElement(event.target);
}
