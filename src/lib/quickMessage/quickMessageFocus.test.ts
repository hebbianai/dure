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
});
