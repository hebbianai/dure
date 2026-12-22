import { useCallback, useEffect, useRef, useState } from "react";
import { type QuickMessageSession, useQuickMessageMirror } from "@/components/quickMessage/useQuickMessageMirror";
import {
	onQuickMessageShown,
	onQuickMessageState,
	quickMessageHide,
	quickMessageTakeFocus,
	quickMessageTell,
} from "@/lib/ipc/quickMessage";
import { disposableListener } from "@/lib/platform/disposableListener";
import { type QuickFocusEvent, quickFocus, quickFocusAfter } from "@/lib/quickMessage/quickMessageFocus";
import { mirrorOn } from "@/lib/quickMessage/quickMessageMirror";
import type { QuickMessageAsk, QuickMessageIntent, QuickStateRef } from "@/lib/quickMessage/quickMessageProtocol";
import { readSavedSettings } from "@/lib/quickMessage/quickMessageSettings";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { subscribeCurrentWindowFocus } from "@/lib/workspace/window/currentWindowFocus";

/** How often a shown box that has not heard the main window asks again. */
const ASK_AGAIN_MS = 1_000;
/** How long a choice or a Send waits for an answer before the box asks the
 * main window again what to show: it may have started again, or another
 * window may hold the box now. */
const ANSWER_MS = 2_000;
/** Linux: a focus loss the window gets back sooner than this is a key another
 * program holds system-wide. On X11 the system reports the focus lost while
 * such a key is down and gives it back at its release. */
const OTHER_PROGRAMS_KEY_MS = 200;

/** The quick message box's window (#3098) and the main window, joined: what
 * the box says goes in order, with the state its words were taken from; a
 * shown box asks until it is answered, and until then takes no words: it
 * shows what the last showing left. A hidden box says nothing more after it
 * said it closed. It closes when its window loses the focus, as on Esc
 * (quickMessageFocus.ts). */
export function useQuickMessageWindow(me: string): {
	session: QuickMessageSession;
	/** Counts the times the box was shown: each takes the focus. */
	shown: number;
	/** The main window has not answered this showing yet. */
	opening: boolean;
} {
	const hidden = useRef(false);
	const focus = useRef(quickFocus());
	/** Whether the box hides now, for what happened to its focus. */
	const step = useCallback((event: QuickFocusEvent) => {
		const next = quickFocusAfter(focus.current, event);
		focus.current = next.focus;
		return next.hide;
	}, []);
	const told = useRef(Promise.resolve());
	/** The state the box's words were taken from, as its mirror has it now. */
	const wordsOn = useRef((): QuickStateRef => ({ host: "", rev: 0 }));
	const say = useCallback(
		(ask: QuickMessageAsk) => {
			if (hidden.current && ask.kind !== "closed") return;
			// The main window brings Dure forward, which takes the focus, then
			// hides the box: the box does not hide itself as well.
			if (ask.kind === "openInDure" || ask.kind === "newAgent") step({ kind: "handOver" });
			const intent = { ...ask, from: me, on: wordsOn.current() } as QuickMessageIntent;
			told.current = told.current
				.then(() => quickMessageTell(intent))
				.catch((error) => console.warn("[quick-message] could not tell the main window", error));
		},
		[me, step],
	);

	const asking = useRef<ReturnType<typeof setInterval>>(undefined);
	const stopAsking = useCallback(() => {
		clearInterval(asking.current);
		asking.current = undefined;
	}, []);
	/** Linux: a loss of the focus still waited on (`OTHER_PROGRAMS_KEY_MS`). */
	const losing = useRef<ReturnType<typeof setTimeout>>(undefined);
	const goHidden = useCallback(() => {
		hidden.current = true;
		// A loss still waited on is told now: left to its timer, it would close
		// a box shown again in the meantime.
		if (losing.current !== undefined) {
			clearTimeout(losing.current);
			losing.current = undefined;
			step({ kind: "focus", focused: false, sending: false });
		}
		step({ kind: "hidden" });
		stopAsking();
		say({ kind: "closed" });
	}, [say, step, stopAsking]);

	const session = useQuickMessageMirror({
		me,
		tell: say,
		hide: () => {
			goHidden();
			quickMessageHide().catch((error) => console.warn("[quick-message] could not hide", error));
		},
	});
	const now = useRef(session);
	now.current = session;
	wordsOn.current = () => mirrorOn(session.latest());

	const [shown, setShown] = useState(0);
	const [opening, setOpening] = useState(false);
	const heard = useRef<number | undefined>(undefined);
	useEffect(() => {
		/** The choice or Send waited on, and since when nothing answered it. */
		let waited: { seq: number; since: number } | undefined;
		const ask = () => {
			const at = Date.now();
			if (heard.current === undefined) {
				setOpening(true);
				say({ kind: "opened" });
				return;
			}
			const { awaits } = now.current.latest();
			if (!awaits) {
				waited = undefined;
				return;
			}
			if (waited?.seq !== awaits.seq) waited = { seq: awaits.seq, since: at };
			// Asked again, never sent again: the first may have arrived.
			if (at - Math.max(waited.since, heard.current) >= ANSWER_MS) {
				waited.since = at;
				say({ kind: "opened" });
			}
		};
		const open = () => {
			hidden.current = false;
			step({ kind: "shown" });
			now.current.shown();
			heard.current = undefined;
			setShown((count) => count + 1);
			void readSavedSettings().catch(() => {});
			say({ kind: "opened" });
			stopAsking();
			asking.current = setInterval(ask, ASK_AGAIN_MS);
		};
		const stopState = disposableListener(
			onQuickMessageState((state) => {
				// A hidden box hears nothing: shown again, it is told afresh.
				if (hidden.current) return;
				heard.current = Date.now();
				setOpening(false);
				now.current.receive(state);
				// Its words landed after its window lost the focus: it closes now,
				// the one way Esc closes it.
				if (step({ kind: "state", sending: now.current.sending() })) now.current.hide();
			}),
		);
		const stopShown = disposableListener(onQuickMessageShown(open));
		const linux = detectDesktopPlatform() === "linux";
		const focusIs = (focused: boolean) => {
			if (step({ kind: "focus", focused, sending: now.current.sending() })) now.current.hide();
		};
		// The box's own window's focus, from the native side: a move between
		// the field and the list stays inside it.
		const stopFocus = subscribeCurrentWindowFocus((focused) => {
			clearTimeout(losing.current);
			losing.current = undefined;
			// A hidden box waits for nothing: what it lost, it lost.
			if (linux && !focused && !hidden.current) {
				losing.current = setTimeout(() => {
					losing.current = undefined;
					focusIs(false);
				}, OTHER_PROGRAMS_KEY_MS);
				return;
			}
			focusIs(focused);
		});
		// Its file picker takes the window's focus and gives it back. It is
		// closed once it says what was picked or that nothing was, or once
		// the page takes a key or a press again.
		const picker = (event: Event) => {
			const { target } = event;
			if (!(target instanceof HTMLInputElement) || target.type !== "file") return;
			step({ kind: "picker", open: event.type === "click" });
			// Linux: a window manager may give the focus to another window
			// when the picker closes, and leave the box on top without it,
			// where Esc never reaches it.
			if (linux && event.type !== "click") {
				quickMessageTakeFocus().catch((error) => console.warn("[quick-message] could not take the focus back", error));
			}
		};
		const touched = () => step({ kind: "touched" });
		const pickerEvents = ["click", "change", "cancel"] as const;
		for (const type of pickerEvents) document.addEventListener(type, picker, true);
		document.addEventListener("keydown", touched, true);
		document.addEventListener("pointerdown", touched, true);
		// Shown with no word from the native side, it says so; hidden, what
		// was typed goes, then that it closed, and nothing after.
		const visibility = () => {
			if (document.visibilityState === "visible") {
				open();
			} else {
				now.current.flush();
				goHidden();
			}
		};
		document.addEventListener("visibilitychange", visibility);
		if (document.visibilityState === "visible") open();
		return () => {
			stopState();
			stopShown();
			stopFocus();
			clearTimeout(losing.current);
			losing.current = undefined;
			for (const type of pickerEvents) document.removeEventListener(type, picker, true);
			document.removeEventListener("keydown", touched, true);
			document.removeEventListener("pointerdown", touched, true);
			document.removeEventListener("visibilitychange", visibility);
			stopAsking();
		};
	}, [say, goHidden, step, stopAsking]);

	return { session, shown, opening };
}
