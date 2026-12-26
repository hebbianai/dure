// When the quick message box (#3098) closes for its window's focus: as on
// Esc, it closes once its window loses a focus it had while shown, the
// draft kept in the main window. What took the focus may be the box's own:
// its file picker, which gives it back, or the main window it asked to come
// forward, which hides it. A Send on its way closes it once it lands, and so
// does a picture being taken for it, over which the system may ask the
// person something: once the picture is in the draft, or was not taken. The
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
	/** A picture is being taken for its draft. */
	taking: boolean;
	/** It lost the focus while its words were on their way. */
	afterSend: boolean;
	/** The person was in it and left before it counted as shown: it closes as
	 * it does. */
	left: boolean;
}

export type QuickFocusEvent =
	| { kind: "shown" }
	| { kind: "hidden" }
	/** `had`: the box had the focus it now lost, though nobody said so here:
	 * macOS may say it before the box's page listens. */
	| { kind: "focus"; focused: boolean; sending: boolean; had?: boolean }
	| { kind: "picker"; open: boolean }
	| { kind: "handOver" }
	/** The taking of a picture for its draft began, or ended with the picture
	 * in the draft or none taken. */
	| { kind: "taking"; on: boolean; sending: boolean }
	/** A key or a press in the box: whatever took its focus is over. */
	| { kind: "touched" }
	/** A state of the main window was taken. */
	| { kind: "state"; sending: boolean };

export function quickFocus(focused = false): QuickFocus {
	return { shown: false, focused, had: false, picking: false, handingOver: false, taking: false, afterSend: false, left: false };
}

/** The box's focus after `event`, and whether the box hides now. */
export function quickFocusAfter(focus: QuickFocus, event: QuickFocusEvent): { focus: QuickFocus; hide: boolean } {
	const stay = (next: QuickFocus) => ({ focus: next, hide: false });
	switch (event.kind) {
		case "shown":
			// The focus may come before the box hears it is shown.
			return {
				focus: { ...quickFocus(focus.focused), shown: true, had: focus.focused, taking: focus.taking },
				hide: focus.left,
			};
		case "hidden":
			return stay(quickFocus(focus.focused));
		case "picker":
			return stay({ ...focus, picking: event.open });
		case "handOver":
			return stay({ ...focus, handingOver: true });
		case "touched":
			return stay({ ...focus, picking: false, handingOver: false });
		case "taking": {
			if (event.on) return stay({ ...focus, taking: true });
			const taken = { ...focus, taking: false };
			// The focus it lost while the picture was taken has not come back:
			// it closes now, as it would have, the picture in its draft.
			if (!focus.taking || focus.focused || !focus.shown || !focus.had) return stay(taken);
			if (focus.picking || focus.handingOver) return stay(taken);
			if (event.sending) return stay({ ...taken, afterSend: true });
			return { focus: taken, hide: true };
		}
		case "focus": {
			if (event.focused) {
				// Back from its picker, from a hand-over that did not hide it, or
				// from elsewhere before a Send landed or a picture was taken: it
				// stays as it is.
				return stay({
					...quickFocus(true),
					shown: focus.shown,
					had: focus.had || focus.shown,
					taking: focus.taking,
				});
			}
			const lost = { ...focus, focused: false, had: focus.had || event.had === true };
			if (!focus.shown) return stay({ ...lost, left: event.had === true });
			if (!lost.had || focus.picking || focus.handingOver || focus.taking) return stay(lost);
			if (event.sending) return stay({ ...lost, afterSend: true });
			return { focus: lost, hide: true };
		}
		case "state":
			if (!focus.afterSend || event.sending) return stay(focus);
			return { focus: { ...focus, afterSend: false }, hide: !focus.focused };
	}
}
