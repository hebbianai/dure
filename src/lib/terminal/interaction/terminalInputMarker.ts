// The one marker that says "this element receives a terminal's keys", on the
// desktop and phone terminals alike. Its name never depends on the UI language
// or on styling, so the app's own key rules, input methods and keyboard tools
// can tell a terminal's input from a text field such as the agent chat box.

/** The attribute every terminal input carries, with an empty value. */
export const TERMINAL_INPUT_ATTRIBUTE = "data-terminal-input";

/** Spread onto a React element to mark it as a terminal's input. */
export const terminalInputMarker = { [TERMINAL_INPUT_ATTRIBUTE]: "" } as const;

/** Whether the element is a terminal's input. */
export function isTerminalInput(element: unknown): boolean {
	return (
		element instanceof Element && element.hasAttribute(TERMINAL_INPUT_ATTRIBUTE)
	);
}
