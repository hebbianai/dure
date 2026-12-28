import { describe, expect, it } from "vitest";
import { type QuickFocus, type QuickFocusEvent, quickFocus, quickFocusAfter } from "@/lib/quickMessage/quickMessageFocus";

/** Whether the box hides at each of `events`, from a box never shown. */
function hides(events: QuickFocusEvent[], from: QuickFocus = quickFocus()): boolean[] {
	let focus = from;
	return events.map((event) => {
		const next = quickFocusAfter(focus, event);
		focus = next.focus;
		return next.hide;
	});
}

/** Whether the box hides at the last of `events`. */
const hidesLast = (events: QuickFocusEvent[]) => hides(events)[events.length - 1];

const focused = { kind: "focus", focused: true, sending: false } as const;
const lost = { kind: "focus", focused: false, sending: false } as const;
const lostSending = { kind: "focus", focused: false, sending: true } as const;

describe("the quick message box's focus (#3098)", () => {
	it("closes when its window loses a focus it had while shown", () => {
		expect(hides([{ kind: "shown" }, focused, lost])).toEqual([false, false, true]);
		// The focus came first, the word that it is shown after.
		expect(hides([focused, { kind: "shown" }, lost])).toEqual([false, false, true]);
	});

	it("loses nothing it never had, nor before it counts as shown", () => {
		expect(hides([{ kind: "shown" }, lost])).toEqual([false, false]);
		expect(hides([focused, lost, { kind: "shown" }])).toEqual([false, false, false]);
		// Hidden and shown again: the focus of the last showing does not count.
		expect(hides([{ kind: "shown" }, focused, { kind: "hidden" }, lost, { kind: "shown" }, lost])).toEqual([
			false,
			false,
			false,
			false,
			false,
			false,
		]);
	});

	it("closes on a loss of a focus it had, though nobody said so before", () => {
		const left = { kind: "focus", focused: false, sending: false, had: true } as const;
		expect(hides([{ kind: "shown" }, left])).toEqual([false, true]);
		// With its own picker open it stays, as ever.
		expect(hidesLast([{ kind: "shown" }, { kind: "picker", open: true }, left])).toBe(false);
		// Lost before it was shown, it closes as it shows, unless the focus came again or it was hidden since.
		expect(hides([left, { kind: "shown" }])).toEqual([false, true]);
		expect(hides([left, focused, { kind: "shown" }])).toEqual([false, false, false]);
		expect(hides([left, { kind: "hidden" }, { kind: "shown" }])).toEqual([false, false, false]);
	});

	it("stays while its own file picker has the focus, picked or not, and closes on a loss after", () => {
		const opened = [{ kind: "shown" }, focused, { kind: "picker", open: true }, lost] as QuickFocusEvent[];
		expect(hides(opened)).toEqual([false, false, false, false]);
		// Cancelled or picked, the picker gives the focus back.
		expect(hides([...opened, focused, lost])).toEqual([false, false, false, false, false, true]);
		expect(hidesLast([...opened, { kind: "picker", open: false }, focused, lost])).toBe(true);
	});

	it("leaves the hiding to the main window it asked to bring Dure forward", () => {
		expect(hides([{ kind: "shown" }, focused, { kind: "handOver" }, lost])).toEqual([false, false, false, false]);
		// Nobody took it up, and the person went on in the box.
		expect(hidesLast([{ kind: "shown" }, focused, { kind: "handOver" }, { kind: "touched" }, lost])).toBe(true);
	});

	it("closes once a Send on its way lands, taken or refused, when its focus went meanwhile", () => {
		const went = [{ kind: "shown" }, focused, lostSending, { kind: "state", sending: true }] as QuickFocusEvent[];
		expect(hides(went)).toEqual([false, false, false, false]);
		expect(hidesLast([...went, { kind: "state", sending: false }])).toBe(true);
		// Back in the box before it landed: it stays.
		expect(hidesLast([...went, focused, { kind: "state", sending: false }])).toBe(false);
		// Hidden by the main window as the Send was taken: nothing more.
		expect(hidesLast([...went, { kind: "hidden" }, { kind: "state", sending: false }])).toBe(false);
	});

	it("stays while a picture is taken for its draft, and closes once that ends when its focus went meanwhile", () => {
		const began = { kind: "taking", on: true, sending: false } as const;
		const ended = { kind: "taking", on: false, sending: false } as const;
		// The system asked the person something over it, or drew over it.
		const taking = [{ kind: "shown" }, focused, began, lost] as QuickFocusEvent[];
		expect(hides(taking)).toEqual([false, false, false, false]);
		expect(hidesLast([...taking, ended])).toBe(true);
		// Back in the box before the picture came: it stays, and closes on
		// the next loss as ever.
		expect(hides([...taking, focused, ended, lost]).slice(4)).toEqual([false, false, true]);
		// The focus never went.
		expect(hides([{ kind: "shown" }, focused, began, ended])).toEqual([false, false, false, false]);
		// The native side tells of the same showing a second time meanwhile.
		expect(hides([{ kind: "shown" }, focused, began, { kind: "shown" }, lost, ended])).toEqual([
			false,
			false,
			false,
			false,
			false,
			true,
		]);
		// A Send went meanwhile: it closes once that lands.
		const sent = [...taking, { kind: "taking", on: false, sending: true }] as QuickFocusEvent[];
		expect(hidesLast(sent)).toBe(false);
		expect(hidesLast([...sent, { kind: "state", sending: false }])).toBe(true);
		// Closed by the person meanwhile, and shown again: the end of that
		// taking closes nothing.
		expect(hidesLast([...taking, { kind: "hidden" }, ended])).toBe(false);
		expect(hidesLast([...taking, { kind: "hidden" }, { kind: "shown" }, focused, ended])).toBe(false);
	});

	it("stays while the microphone opens, holds through Allow, and releases picture and microphone holds independently (#4878)", () => {
		const opening = { kind: "microphone", phase: "opening", sending: false } as const;
		const listening = { kind: "microphone", phase: "listening", sending: false } as const;
		const idle = { kind: "microphone", phase: "idle", sending: false } as const;
		const takeOn = { kind: "taking", on: true, sending: false } as const;
		const takeOff = { kind: "taking", on: false, sending: false } as const;

		// Focus lost to the permission prompt while opening: stays open; Allow
		// enters refocusing (requesting focus) instead of hiding, and a later loss hides.
		let state = quickFocus();
		for (const event of [{ kind: "shown" }, focused, opening, lost] as QuickFocusEvent[]) {
			const next = quickFocusAfter(state, event);
			expect(next.hide).toBe(false);
			state = next.focus;
		}
		const allowed = quickFocusAfter(state, listening);
		expect(allowed.hide).toBe(false);
		expect(allowed.takeFocus).toBe(true);
		expect(allowed.focus.microphone).toBe("refocusing");
		const back = quickFocusAfter(allowed.focus, focused);
		expect(back.hide).toBe(false);
		expect(back.focus.microphone).toBeNull();
		expect(quickFocusAfter(back.focus, lost).hide).toBe(true);

		// Another loss while still refocusing clears refocusing and hides at once.
		expect(quickFocusAfter(allowed.focus, lost).hide).toBe(true);

		// Ending or cancelling the recording while still refocusing releases cleanly and hides.
		const endedRefocusing = quickFocusAfter(allowed.focus, idle);
		expect(endedRefocusing.hide).toBe(true);
		expect(endedRefocusing.focus.microphone).toBeNull();

		// Opening failed or timed out while unfocused: hides (or waits for a Send).
		expect(hidesLast([{ kind: "shown" }, focused, opening, lost, idle])).toBe(true);
		expect(
			hides([
				{ kind: "shown" },
				focused,
				opening,
				lost,
				{ kind: "microphone", phase: "idle", sending: true },
				{ kind: "state", sending: false },
			]).slice(4),
		).toEqual([false, true]);

		// Duplicate shown while opening or refocusing and unfocused preserves `had` so a later idle still hides.
		expect(hidesLast([{ kind: "shown" }, focused, opening, lost, { kind: "shown" }, idle])).toBe(true);
		expect(hidesLast([{ kind: "shown" }, focused, opening, lost, listening, { kind: "shown" }, idle])).toBe(true);

		// Picture and microphone holds are independent; Allow never steals focus while taking,
		// and focus is reclaimed once taking ends.
		let both = quickFocus();
		for (const event of [{ kind: "shown" }, focused, takeOn, opening, lost] as QuickFocusEvent[]) {
			both = quickFocusAfter(both, event).focus;
		}
		const allowedWhileTaking = quickFocusAfter(both, listening);
		expect(allowedWhileTaking.hide).toBe(false);
		expect(allowedWhileTaking.takeFocus).toBeUndefined();
		expect(allowedWhileTaking.focus.microphone).toBe("refocusing");
		// Picture ending right after Allow does not close the live recording and requests focus now.
		const afterTake = quickFocusAfter(allowedWhileTaking.focus, takeOff);
		expect(afterTake.hide).toBe(false);
		expect(afterTake.takeFocus).toBe(true);

		// Picture ending while microphone is still opening does not hide; idle hides once both end.
		expect(hides([{ kind: "shown" }, focused, takeOn, opening, lost, takeOff, idle]).slice(5)).toEqual([false, true]);
		// Microphone going idle while picture is still taking waits for the picture to end.
		expect(hides([{ kind: "shown" }, focused, takeOn, opening, lost, idle, takeOff]).slice(5)).toEqual([false, true]);
	});
});
