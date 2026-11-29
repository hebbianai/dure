// A plain Esc that nothing on the page has claimed: no terminal, agent TUI,
// editor or text input holds it, no dialog or menu dismissed itself with it,
// no IME composition is open and no modifier is held. Views that close or
// restore something on Esc act only on this one. The module imports no
// store or React.

export interface EscapeKey {
	readonly key: string;
	readonly target: EventTarget | null;
	readonly defaultPrevented: boolean;
	readonly isComposing?: boolean;
	readonly metaKey: boolean;
	readonly ctrlKey: boolean;
	readonly altKey: boolean;
	readonly shiftKey: boolean;
}

/** Surfaces that own Esc themselves: terminals and agent TUIs, editors, and
 * open dialogs or menus. Text inputs are matched by element type below. */
const ESCAPE_OWNERS = [
	".xterm",
	"[data-terminal-surface-id]",
	".cm-editor",
	"[contenteditable]:not([contenteditable='false'])",
	"[role='dialog']",
	"[role='alertdialog']",
	"[role='menu']",
	"[role='listbox']",
].join(",");

/** Whether a keydown is a plain Esc that a view may act on. Esc is never
 * taken from a terminal, agent TUI, editor or text input, nor from a layer
 * that already handled it (Radix dialogs and menus prevent the default when
 * they dismiss). */
export function isUnclaimedEscape(event: EscapeKey): boolean {
	if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) {
		return false;
	}
	if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) {
		return false;
	}
	const target = event.target;
	if (!(target instanceof Element)) return true;
	if (
		target instanceof HTMLInputElement ||
		target instanceof HTMLTextAreaElement ||
		target instanceof HTMLSelectElement ||
		(target instanceof HTMLElement && target.isContentEditable)
	) {
		return false;
	}
	return target.closest(ESCAPE_OWNERS) === null;
}
