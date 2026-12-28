// When the quick message box (#3098) closes for its window's focus: as on
// Esc, it closes once its window loses a focus it had while shown, the
// draft kept in the main window. What took the focus may be the box's own:
// its file picker, which gives it back, or the main window it asked to come
// forward, which hides it. A Send on its way closes it once it lands, and so
// do a picture being taken or a microphone being opened for it, over which
// the system may ask the person something: once that ends or the picture is
// in the draft. The window's hook tells this what happened and hides the box
// when it answers so.

import type { MicrophonePhase } from "@/lib/dictation/dictationProvider";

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
	/** Opening the microphone (holding against a system permission prompt), or
	 * waiting for focus to settle back after the microphone just started
	 * listening so a concurrent picture end does not close the live recording. */
	microphone: "opening" | "refocusing" | null;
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
	/** The box's microphone began opening, started listening, or went idle. */
	| { kind: "microphone"; phase: MicrophonePhase; sending: boolean }
	/** A key or a press in the box: whatever took its focus is over. */
	| { kind: "touched" }
	/** A state of the main window was taken. */
	| { kind: "state"; sending: boolean };

export function quickFocus(focused = false): QuickFocus {
	return {
		shown: false,
		focused,
		had: false,
		picking: false,
		handingOver: false,
		taking: false,
		microphone: null,
		afterSend: false,
		left: false,
	};
}

/** The box's focus after `event`, and whether the box hides or reclaims focus. */
export function quickFocusAfter(
	focus: QuickFocus,
	event: QuickFocusEvent,
): { focus: QuickFocus; hide: boolean; takeFocus?: boolean } {
	const stay = (next: QuickFocus) => ({ focus: next, hide: false });
	const released = (next: QuickFocus, sending: boolean, listening = false) => {
		if (next.focused || !next.shown || !next.had || next.picking || next.handingOver) return stay(next);
		if (next.taking) {
			// Do not steal focus while a picture is still being taken, and keep
			// the live recording from closing if the picture ends before focus returns.
			return stay(listening ? { ...next, microphone: "refocusing" } : next);
		}
		// Hiding right as recording starts would cancel the first press.
		if (listening) return { ...stay({ ...next, microphone: "refocusing" }), takeFocus: true };
		if (next.microphone) {
			return next.microphone === "refocusing" ? { ...stay(next), takeFocus: true } : stay(next);
		}
		if (sending) return stay({ ...next, afterSend: true });
		return { focus: next, hide: true };
	};
	const opening = focus.microphone === "opening";
	switch (event.kind) {
		case "shown":
			// The focus may come before the box hears it is shown.
			return {
				focus: {
					...quickFocus(focus.focused),
					shown: true,
					had: focus.focused || ((focus.taking || focus.microphone !== null) && focus.had),
					taking: focus.taking,
					microphone: focus.microphone,
				},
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
		case "taking":
			if (event.on) return stay({ ...focus, taking: true });
			if (!focus.taking) return stay(focus);
			return released({ ...focus, taking: false }, event.sending);
		case "microphone":
			if (event.phase === "opening") return stay({ ...focus, microphone: "opening" });
			if (event.phase === "listening") {
				if (!opening) return stay(focus);
				return released({ ...focus, microphone: null }, event.sending, true);
			}
			if (!focus.microphone) return stay(focus);
			return released({ ...focus, microphone: null }, event.sending);
		case "focus": {
			const microphone = opening ? focus.microphone : null;
			if (event.focused) {
				// Back from its picker, from a hand-over that did not hide it, or
				// from elsewhere before a Send landed or a picture was taken: it
				// stays as it is.
				return stay({
					...quickFocus(true),
					shown: focus.shown,
					had: focus.had || focus.shown,
					taking: focus.taking,
					microphone,
				});
			}
			const lost: QuickFocus = { ...focus, microphone, focused: false, had: focus.had || event.had === true };
			if (!focus.shown) return stay({ ...lost, left: event.had === true });
			if (!lost.had || focus.picking || focus.handingOver || focus.taking || opening) return stay(lost);
			if (event.sending) return stay({ ...lost, afterSend: true });
			return { focus: lost, hide: true };
		}
		case "state":
			if (!focus.afterSend || event.sending) return stay(focus);
			return { focus: { ...focus, afterSend: false }, hide: !focus.focused };
	}
}
