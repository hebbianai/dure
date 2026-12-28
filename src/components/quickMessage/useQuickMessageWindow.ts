import { useCallback, useEffect, useRef, useState } from "react";
import { type QuickMessageSession, useQuickMessageMirror } from "@/components/quickMessage/useQuickMessageMirror";
import type { MicrophonePhase } from "@/lib/dictation/dictationProvider";
import {
	onQuickMessageHidden,
	onQuickMessageInBox,
	onQuickMessageShown,
	onQuickMessageState,
	quickMessageHide,
	quickMessageInBox,
	quickMessageOnScreen,
	quickMessageTakeFocus,
	quickMessageTell,
} from "@/lib/ipc/quickMessage";
import { disposableListener } from "@/lib/platform/disposableListener";
import { type QuickFocusEvent, quickFocus, quickFocusAfter } from "@/lib/quickMessage/quickMessageFocus";
import { mirrorOn, mirrorUnanswered } from "@/lib/quickMessage/quickMessageMirror";
import type { QuickMessageAsk, QuickMessageIntent, QuickStateRef } from "@/lib/quickMessage/quickMessageProtocol";
import { readSavedSettings } from "@/lib/quickMessage/quickMessageSettings";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import { subscribeCurrentWindowFocus } from "@/lib/workspace/window/currentWindowFocus";

/** How often a shown box whose showing the main window has not answered
 * asks again. */
const ASK_AGAIN_MS = 1_000;
/** How long a choice or a Send waits for an answer before the box asks the
 * main window again what to show: it may have started again, or another
 * window may hold the box now. */
const ANSWER_MS = 2_000;
/** Linux: a focus loss the window gets back sooner than this is a key another
 * program holds system-wide. On X11 the system reports the focus lost while
 * such a key is down and gives it back at its release. */
const OTHER_PROGRAMS_KEY_MS = 200;

function takeFocus() {
	quickMessageTakeFocus().catch((error) => console.warn("[quick-message] could not take the focus back", error));
}

/** The quick message box's window (#3098) and the main window, joined: what
 * the box says goes in order, with the state its words were taken from. One
 * time it comes from hidden is one showing, numbered, though both the
 * native side and the page's own visibility tell of it; a shown box asks
 * until that showing is answered, and takes keys meanwhile
 * (useQuickMessageMirror.ts). A hidden box says nothing more after it said
 * it closed, which it says once a Send it hid with is over. It closes when
 * its window loses the focus, as on Esc (quickMessageFocus.ts). */
export function useQuickMessageWindow(me: string): {
	session: QuickMessageSession;
	/** Counts the times the box was shown: each takes the focus. */
	shown: number;
	/** The main window has not answered this showing yet. */
	opening: boolean;
	/** A picture is being taken for the draft, or that ended, the picture in
	 * the draft or none taken: the box does not close under it meanwhile,
	 * and closes then if its window lost the focus (quickMessageFocus.ts). */
	taking(on: boolean): void;
	/** Dictation is opening the microphone, listening, or idle: the box stays
	 * open while opening so a system permission prompt does not close it. */
	microphone(phase: MicrophonePhase): void;
	/** Whether the box's draft still takes what was read or taken for it: a
	 * box the person closed takes nothing more, but for one that hid with a
	 * Send on its way. */
	takesIn(): boolean;
	/** A Send the person pressed waits for a file or a picture on its way to
	 * the draft, or that wait is over: the Send went into the mirror, or
	 * will not go. Until then the box is as with a Send on its way: it does
	 * not close under it, and hidden it still takes the file in and tells
	 * the main window. */
	held(on: boolean): void;
} {
	/** Not shown: before its first showing, and from each time it hides. */
	const hidden = useRef(true);
	/** Its showings, counted: the main window answers each by its number. */
	const showings = useRef(0);
	/** Which of the two that tell of a showing have told of this one. */
	const toldBy = useRef({ native: false, page: false });
	const focus = useRef(quickFocus());
	/** Incremented on every native macOS `in-box` event so an in-flight
	 * `quickMessageInBox()` query never overrides a newer event. */
	const inBoxSeq = useRef(0);
	/** Invalidates any stale `quickMessageInBox()` check on a newer transition or unmount. */
	const micCheck = useRef(0);
	/** Whether the box hides now, for what happened to its focus. */
	const step = useCallback((event: QuickFocusEvent) => {
		const next = quickFocusAfter(focus.current, event);
		focus.current = next.focus;
		// macOS panels reclaim keys natively via panel::take_keys; calling
		// setFocus() there activates Dure across full-screen Spaces.
		if (next.takeFocus && detectDesktopPlatform() !== "macos") takeFocus();
		return next.hide;
	}, []);
	const told = useRef(Promise.resolve());
	/** The state the box's words were taken from, as its mirror has it now. */
	const wordsOn = useRef((): QuickStateRef => ({ host: "", rev: 0 }));
	/** Whether a Send of the box is on its way, as its mirror has it now. */
	const sendingNow = useRef((): boolean => false);
	/** A Send the person pressed that waits for a file on its way to the
	 * draft: not in the mirror yet (`held`). */
	const heldSend = useRef(false);
	/** Whether a Send of the box is on its way, held or in its mirror. */
	const onItsWay = useCallback(() => heldSend.current || sendingNow.current(), []);
	/** Hidden with a Send on its way: it has not said it closed yet, and
	 * hears and asks the main window until that Send is over (`goHidden`). */
	const leaving = useRef(false);
	const say = useCallback(
		(ask: QuickMessageAsk) => {
			if (hidden.current && !leaving.current && ask.kind !== "closed") return;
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
	/** Says it closed: it asks, says and hears nothing more until shown again. */
	const sayClosed = useCallback(() => {
		leaving.current = false;
		stopAsking();
		say({ kind: "closed" });
	}, [say, stopAsking]);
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
		// An Enter the person pressed is not taken back by hiding the box: one
		// that waits for the main window's answer to this showing, or for the
		// main window to take it in hand, still ends as it would have with
		// the box shown, and only then does the box say it closed (`left`).
		// So does one that waits for a file still being read.
		if (onItsWay()) leaving.current = true;
		else sayClosed();
	}, [sayClosed, step, onItsWay]);
	/** The Send it hid with is over, sent or not: now it closed. */
	const left = useCallback(() => {
		if (leaving.current && !onItsWay()) sayClosed();
	}, [sayClosed, onItsWay]);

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
	sendingNow.current = session.sending;

	const [shown, setShown] = useState(0);
	const [opening, setOpening] = useState(false);
	const heard = useRef(0);
	useEffect(() => {
		/** The choice or Send waited on, and since when nothing answered it. */
		let waited: { seq: number; since: number } | undefined;
		const ask = () => {
			const at = Date.now();
			const latest = now.current.latest();
			if (mirrorUnanswered(latest)) {
				setOpening(true);
				say({ kind: "opened", opening: showings.current });
				return;
			}
			const { awaits } = latest;
			if (!awaits) {
				waited = undefined;
				// Hidden, with a Send the main window has in hand: nothing is left
				// to ask for, and the box only hears how it ends. One still held
				// for a file has yet to be told.
				if (hidden.current && !heldSend.current) stopAsking();
				return;
			}
			if (waited?.seq !== awaits.seq) waited = { seq: awaits.seq, since: at };
			// Asked again, never sent again: the first may have arrived.
			if (at - Math.max(waited.since, heard.current) >= ANSWER_MS) {
				waited.since = at;
				say({ kind: "opened", opening: showings.current });
			}
		};
		// The native side says the box is shown, and the page sees itself
		// become visible: two words for one showing, in either order. The
		// second of them joins the showing the first began. A word from the
		// one that already told of this showing is the box shown again, as is
		// any word after the box hid.
		const open = (by: "native" | "page") => {
			const left = step({ kind: "shown" });
			if (hidden.current || toldBy.current[by]) {
				hidden.current = false;
				toldBy.current = { native: false, page: false };
				showings.current += 1;
				now.current.shown(showings.current);
				setShown((count) => count + 1);
				void readSavedSettings().catch(() => {});
				stopAsking();
				asking.current = setInterval(ask, ASK_AGAIN_MS);
			}
			toldBy.current[by] = true;
			// Asked either way what to show: the same showing, by its number.
			say({ kind: "opened", opening: showings.current });
			if (left) now.current.hide();
		};
		const stopState = disposableListener(
			onQuickMessageState((state) => {
				// A hidden box hears nothing: shown again, it is told afresh. But
				// for the end of a Send it hid with.
				if (hidden.current && !leaving.current) return;
				heard.current = Date.now();
				now.current.receive(state);
				if (hidden.current) return left();
				if (!mirrorUnanswered(now.current.latest())) setOpening(false);
				// Its words landed after its window lost the focus: it closes now,
				// the one way Esc closes it.
				if (step({ kind: "state", sending: onItsWay() })) now.current.hide();
			}),
		);
		const stopShown = disposableListener(onQuickMessageShown(() => open("native")));
		const platform = detectDesktopPlatform();
		const linux = platform === "linux";
		const macos = platform === "macos";
		// Hidden, what was typed goes, then that it closed, and nothing after.
		const hid = () => {
			now.current.leave();
			goHidden();
		};
		const stopHidden = macos ? disposableListener(onQuickMessageHidden(() => !hidden.current && hid())) : undefined;
		const focusIs = (focused: boolean, had = false) => {
			if (step({ kind: "focus", focused, had, sending: onItsWay() })) now.current.hide();
		};
		// The box's own window's focus, from the native side: a move between
		// the field and the list stays inside it. On macOS the window is a
		// panel, which is not told when the person goes to another app and is
		// told it lost the keys when the system's emoji picker takes them: the
		// native side says where the person is instead, and that they left only
		// of one who was in the box.
		const stopFocus =
			macos
				? disposableListener(
						onQuickMessageInBox((inBox) => {
							inBoxSeq.current += 1;
							focusIs(inBox, true);
						}),
					)
				: subscribeCurrentWindowFocus((focused) => {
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
			if (linux && event.type !== "click") takeFocus();
		};
		const touched = () => step({ kind: "touched" });
		const pickerEvents = ["click", "change", "cancel"] as const;
		for (const type of pickerEvents) document.addEventListener(type, picker, true);
		document.addEventListener("keydown", touched, true);
		document.addEventListener("pointerdown", touched, true);
		// macOS tells the page that it is not seen also while another window
		// covers the whole box, as the box's own file window does, and says
		// which files were chosen before it says the page is seen again. The
		// box is shown all along: there the native side says when it hid, and
		// is asked, as it may have said so before the page listened.
		let covered = false;
		const cover = async () => {
			covered = true;
			const showing = showings.current;
			if (await quickMessageOnScreen()) return;
			// Not of a box shown again since.
			if (!hidden.current && showings.current === showing && document.visibilityState === "hidden") hid();
		};
		// Shown with no word from the native side, it says so.
		const visibility = () => {
			if (document.visibilityState === "visible") {
				const uncovered = covered && !hidden.current;
				covered = false;
				if (!uncovered) open("page");
			} else if (!macos) hid();
			else if (!hidden.current) void cover();
		};
		document.addEventListener("visibilitychange", visibility);
		if (document.visibilityState === "visible") open("page");
		return () => {
			micCheck.current += 1;
			stopState();
			stopShown();
			stopHidden?.();
			stopFocus();
			clearTimeout(losing.current);
			losing.current = undefined;
			for (const type of pickerEvents) document.removeEventListener(type, picker, true);
			document.removeEventListener("keydown", touched, true);
			document.removeEventListener("pointerdown", touched, true);
			document.removeEventListener("visibilitychange", visibility);
			stopAsking();
		};
	}, [say, goHidden, left, step, stopAsking, onItsWay]);

	const taking = useCallback(
		(on: boolean) => {
			if (step({ kind: "taking", on, sending: onItsWay() })) now.current.hide();
		},
		[step, onItsWay],
	);
	const microphone = useCallback(
		(phase: MicrophonePhase) => {
			micCheck.current += 1;
			const check = micCheck.current;
			const leavingOpening = focus.current.microphone === "opening" && phase !== "opening";
			if (detectDesktopPlatform() === "macos" && leavingOpening && !focus.current.focused) {
				// Rust updated `away` and panel keys before `dictation_start` settled,
				// but an `in-box` event may still be in flight or `person_left` may
				// have fired in the gap. Read Rust's authoritative state once before
				// deciding whether to stay or hide.
				const showing = showings.current;
				const seenInBox = inBoxSeq.current;
				void quickMessageInBox().then((inBox) => {
					if (hidden.current || showings.current !== showing || micCheck.current !== check) return;
					if (inBox === null) return;
					const authoritative = inBoxSeq.current !== seenInBox ? focus.current.focused : inBox;
					if (authoritative === true) {
						step({ kind: "focus", focused: true, had: true, sending: onItsWay() });
						if (step({ kind: "microphone", phase, sending: onItsWay() })) now.current.hide();
						return;
					}
					// `authoritative === false`: Rust already finished opening and reports
					// the person left, so release as idle to hide instead of entering
					// refocusing with no macOS takeFocus() call.
					const resolved = authoritative === false ? "idle" : phase;
					if (step({ kind: "microphone", phase: resolved, sending: onItsWay() })) now.current.hide();
				});
				return;
			}
			if (step({ kind: "microphone", phase, sending: onItsWay() })) now.current.hide();
		},
		[step, onItsWay],
	);
	const takesIn = useCallback(() => !hidden.current || leaving.current, []);
	const held = useCallback(
		(on: boolean) => {
			heldSend.current = on;
			if (on) return;
			// Over: hidden, it closed now unless the Send went; shown, it closes
			// as after a Send that landed, where its window lost the focus.
			if (hidden.current) left();
			else if (step({ kind: "state", sending: onItsWay() })) now.current.hide();
		},
		[left, step, onItsWay],
	);
	return { session, shown, opening, taking, microphone, takesIn, held };
}
