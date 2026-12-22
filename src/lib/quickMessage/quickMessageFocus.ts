// When the quick message box (#3098) closes for its window's focus: as on
// Esc, it closes once its window loses a focus it had while shown, the
// draft kept in the main window. What took the focus may be the box's own:
// its file picker, which gives it back, or the main window it asked to come
// forward, which hides it. A Send on its way closes it once it lands. The
// window's hook tells this what happened and hides the box when it answers so.

export interface QuickFocus {
	/** The box counts as shown: it said it opened and has not closed since. */
	shown: boolean;
	/** Its window has the focus now. */
	focused: boolean;
	/** Its window had the focus while shown: one never given it has lost
	 * nothing. */
	had: boolean;
	/** Its own file picker is open. */
	picking: boolean;
	/** It asked the main window to bring Dure forward, which hides it. */
	handingOver: boolean;
	/** It lost the focus while its words were on their way. */
	afterSend: boolean;
}

export type QuickFocusEvent =
	| { kind: "shown" }
	| { kind: "hidden" }
	| { kind: "focus"; focused: boolean; sending: boolean }
	| { kind: "picker"; open: boolean }
	| { kind: "handOver" }
	/** A key or a press in the box: whatever took its focus is over. */
	| { kind: "touched" }
	/** A state of the main window was taken. */
	| { kind: "state"; sending: boolean };

export function quickFocus(focused = false): QuickFocus {
	return { shown: false, focused, had: false, picking: false, handingOver: false, afterSend: false };
}

/** The box's focus after `event`, and whether the box hides now. */
export function quickFocusAfter(focus: QuickFocus, event: QuickFocusEvent): { focus: QuickFocus; hide: boolean } {
	const stay = (next: QuickFocus) => ({ focus: next, hide: false });
	switch (event.kind) {
		case "shown":
			// The focus may come before the box hears it is shown.
			return stay({ ...quickFocus(focus.focused), shown: true, had: focus.focused });
		case "hidden":
			return stay(quickFocus(focus.focused));
		case "picker":
			return stay({ ...focus, picking: event.open });
		case "handOver":
			return stay({ ...focus, handingOver: true });
		case "touched":
			return stay({ ...focus, picking: false, handingOver: false });
		case "focus": {
			if (event.focused) {
				// Back from its picker, from a hand-over that did not hide it, or
				// from elsewhere before a Send landed: it stays as it is.
				return stay({ ...quickFocus(true), shown: focus.shown, had: focus.had || focus.shown });
			}
			const lost = { ...focus, focused: false };
			if (!focus.shown || !focus.had || focus.picking || focus.handingOver) return stay(lost);
			if (event.sending) return stay({ ...lost, afterSend: true });
			return { focus: lost, hide: true };
		}
		case "state":
			if (!focus.afterSend || event.sending) return stay(focus);
			return { focus: { ...focus, afterSend: false }, hide: !focus.focused };
	}
}
