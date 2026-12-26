// Whether the user's last input to a document was the keyboard or a pointer.
//
// `:focus-visible` looked like the engine's own answer, and in Chromium and in
// Playwright's WebKit it is: focus a script moves after a click does not match.
// The app's WKWebView disagrees — a dialog opened by mouse handed its first
// control a focus ring (owner report 2026-09-18, the Connections dialog) — so
// focus the user never moved cannot be told apart by asking the engine. The
// input events themselves can: every webview delivers them the same way.
//
// Capture-phase listeners on the document, so a handler that stops a press
// from bubbling (pane chrome does) still counts. Each Tauri window runs its
// own copy of the app against its own document, tracked from import; any
// other document is tracked from the first time it is asked about.

// A key, or null for a pointer press.
const lastInputs = new WeakMap<Document, string | null>();
const focusInputs = new WeakMap<Document, string | null>();
// When a text field, or a terminal, last took a key or text.
const lastTyped = new WeakMap<Document, number>();

// Held on the way to a click (⌘-click, shift-click): not keyboard use.
const MODIFIER_KEYS = new Set(["Alt", "AltGraph", "Control", "Meta", "Shift"]);

// The keys that walk focus from one control to the next: Tab everywhere, the
// rest inside toolbars, tab lists and radio groups.
const FOCUS_KEYS = new Set([
	"Tab",
	"ArrowUp",
	"ArrowDown",
	"ArrowLeft",
	"ArrowRight",
	"Home",
	"End",
	"PageUp",
	"PageDown",
]);

const TEXT_FIELD = "input, textarea, [contenteditable]:not([contenteditable='false'])";

/** Start listening to `doc`. The app's own document is tracked from import. */
export function trackInputModality(doc: Document) {
	if (lastInputs.has(doc)) return;
	// Nothing seen yet: assume the keyboard, which keeps focus handling as the
	// platform defines it until a real press says otherwise.
	lastInputs.set(doc, "");
	focusInputs.set(doc, null);
	const typed = ({ target }: Event) => {
		const element = target as Partial<Element> | null;
		if (element?.closest?.(TEXT_FIELD)) lastTyped.set(doc, performance.now());
	};
	doc.addEventListener("keydown", typed, true);
	// Dictation, a paste from the menu and some input methods send no key.
	doc.addEventListener("input", typed, true);
	doc.addEventListener(
		"keydown",
		(event) => {
			if (!MODIFIER_KEYS.has(event.key)) lastInputs.set(doc, event.key);
			focusInputs.set(
				doc,
				FOCUS_KEYS.has(event.key) &&
					!event.altKey &&
					!event.ctrlKey &&
					!event.metaKey
					? event.key
					: null,
			);
		},
		true,
	);
	const clearFocusInput = () => focusInputs.set(doc, null);
	doc.addEventListener(
		"keyup",
		(event) => {
			if (event.key === focusInputs.get(doc)) clearFocusInput();
		},
		true,
	);
	doc.addEventListener(
		"pointerdown",
		() => {
			lastInputs.set(doc, null);
			clearFocusInput();
		},
		true,
	);
	doc.addEventListener("pointermove", clearFocusInput, true);
	doc.defaultView?.addEventListener("blur", clearFocusInput);
	doc.addEventListener("visibilitychange", () => {
		if (doc.hidden) clearFocusInput();
	});
}

if (typeof document !== "undefined") trackInputModality(document);

/** True when the last thing the user did in `doc` was press a key. */
export function lastInputWasKeyboard(doc: Document): boolean {
	trackInputModality(doc);
	return lastInputs.get(doc) !== null;
}

/**
 * True during a key gesture that moves focus. Narrower than
 * keyboard use on purpose: Enter that opens a dialog and Escape that closes
 * one also move focus, but the user did not walk to where it landed. Releasing
 * the key or leaving the window retires the gesture; later focus restoration
 * must not reuse a Tab or arrow pressed in a different interaction.
 */
export function lastInputMovedFocus(doc: Document): boolean {
	trackInputModality(doc);
	return focusInputs.get(doc) != null;
}

/** How long ago the person last typed in `doc`; Infinity if they have not. */
export function msSinceTyping(doc: Document): number {
	trackInputModality(doc);
	return performance.now() - (lastTyped.get(doc) ?? Number.NEGATIVE_INFINITY);
}
