import { describe, expect, it } from "vitest";
import {
	mirrorAttach,
	mirrorAwaitsSend,
	mirrorChoose,
	mirrorChoosing,
	mirrorDetach,
	mirrorLeaves,
	mirrorOn,
	mirrorSend,
	mirrorShown,
	mirrorState,
	mirrorTypedUnanswered,
	mirrorUnanswered,
	mirrorWaits,
	mirrorWrite,
	type QuickMirror,
	quickMirror,
} from "@/lib/quickMessage/quickMessageMirror";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";

const lead: QuickRecipient = { id: "lead", name: "lead", waits: false, kind: "message", files: true };
const docs: QuickRecipient = { id: "docs", name: "docs", waits: false, kind: "opensInDure", files: false };

const state = (more: Partial<QuickMessageState> & { body?: string }): QuickMessageState => {
	const { body = "", ...rest } = more;
	return {
		host: "host-1",
		rev: 1,
		recipients: [lead],
		chosen: "lead",
		draft: { body, files: [], sending: false },
		applied: { from: "box-1", seq: 0 },
		...rest,
	};
};

/** The mirror a state leaves, or the one before when it was dropped. */
const take = (mirror: QuickMirror, next: QuickMessageState) => mirrorState(mirror, next)?.mirror ?? mirror;
/** The box as it comes up for its showing `opening`, having last shown `last`. */
const shown = (mirror: QuickMirror, last: QuickMessageState | undefined, opening = 2) =>
	mirrorShown(mirror, last, opening).mirror;
/** A state that names the box's showing `count`: sent since it opened for it. */
const answer = (count: number, more: Parameters<typeof state>[0]) => state({ opening: { from: "box-1", count }, ...more });

describe("the quick message box's words", () => {
	it("takes the main window's words and recipient before anything is typed", () => {
		expect(take(quickMirror("box-1"), state({ body: "From Work" }))).toMatchObject({
			to: "lead",
			body: "From Work",
			rev: 1,
		});
	});

	it("keeps what is typed while its edits are on their way, then follows the main window", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "" }));
		mirror = mirrorWrite(mirror, "Sh");
		mirror = mirrorWrite(mirror, "Ship");
		// An echo of the first edit: the words typed since stay.
		mirror = take(mirror, state({ rev: 2, body: "Sh", applied: { from: "box-1", seq: 1 } }));
		expect(mirror.body).toBe("Ship");
		// Every edit applied: words written in Work since are taken.
		mirror = take(mirror, state({ rev: 3, body: "Ship it", applied: { from: "box-1", seq: 2 } }));
		expect(mirror.body).toBe("Ship it");
	});

	it("drops the whole of a state no newer than one taken from the same main window", () => {
		const mirror = take(quickMirror("box-1"), state({ rev: 5, body: "New" }));
		expect(mirrorState(mirror, state({ rev: 4, body: "Old" }))).toBeUndefined();
		expect(mirrorState(mirror, state({ rev: 5, body: "Old" }))).toBeUndefined();
	});

	it("names the state its words were taken from, not a later one it only heard while the person typed", () => {
		expect(mirrorOn(quickMirror("box-1"))).toEqual({ host: "", rev: 0 });
		let mirror = take(quickMirror("box-1"), state({ rev: 4, body: "Ship" }));
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 4 });
		mirror = mirrorWrite(mirror, "Ship it");
		// Another's change of the draft, heard while the box's edit is on its
		// way: the words typed were not typed on it.
		mirror = take(mirror, state({ rev: 5, body: "From Work" }));
		expect(mirror).toMatchObject({ body: "Ship it", rev: 5 });
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 4 });
		// Its edit answered, the words are the main window's again.
		mirror = take(mirror, state({ rev: 6, body: "From Work", applied: { from: "box-1", seq: 1 } }));
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 6 });
		// Words kept with nobody to go to are of no state newer than theirs.
		mirror = mirrorWrite(mirror, "From Work, kept");
		mirror = take(mirror, state({ rev: 7, chosen: null, draft: null, applied: { from: "box-1", seq: 2, unwritten: true } }));
		expect(mirror).toMatchObject({ to: null, body: "From Work, kept" });
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 6 });
	});

	it("takes keys at once as it comes up and tells none of them; where the showing's answer shows what the box showed, they stand and are written then, as typed on that state", () => {
		const last = state({ rev: 4, body: "Old" });
		let mirror = shown(take(quickMirror("box-1"), last), last);
		expect(mirrorUnanswered(mirror)).toBe(true);
		// The field is the person's at once: nothing is waited for.
		expect(mirrorWaits(mirror)).toBe(false);
		expect(mirror).toMatchObject({ to: "lead", body: "Old" });
		expect(mirrorTypedUnanswered(mirror)).toBe(false);
		mirror = mirrorWrite(mirror, "Old, and");
		mirror = mirrorWrite(mirror, "Old, and more");
		expect(mirrorTypedUnanswered(mirror)).toBe(true);
		const verdict = mirrorState(mirror, answer(2, { rev: 5, body: "Old" }));
		expect(verdict).toMatchObject({
			first: "same",
			mirror: { to: "lead", body: "Old, and more", awaits: null },
			asks: [{ kind: "write", seq: 3, to: "lead", body: "Old, and more" }],
		});
		mirror = verdict?.mirror as QuickMirror;
		expect(mirrorUnanswered(mirror)).toBe(false);
		// Written as typed on the answer, not on what the last showing left.
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 5 });
		// Until the main window has them, they stay as typed; then it is followed.
		expect(take(mirror, answer(2, { rev: 6, body: "Old" })).body).toBe("Old, and more");
		mirror = take(mirror, answer(2, { rev: 7, body: "Old, and more!", applied: { from: "box-1", seq: 3 } }));
		expect(mirror.body).toBe("Old, and more!");
	});

	it("drops what was typed as it came up where the answer shows another draft: other words, another or no recipient, a file or a reply the box did not show", () => {
		const last = state({ rev: 4, body: "Old" });
		const typed = mirrorWrite(shown(take(quickMirror("box-1"), last), last), "Old, and more");
		const file = { id: "file-1", fileName: "a.txt", mediaType: "text/plain", bytes: 4 };
		for (const changed of [
			{ body: "New words" },
			{ chosen: "ray", body: "Old" },
			{ chosen: null, draft: null },
			{ draft: { body: "Old", files: [file], sending: false } },
			{ draft: { body: "Old", files: [], sending: false, quote: { is: "words" as const, name: "lead", words: "Why?" } } },
		]) {
			const verdict = mirrorState(typed, answer(2, { rev: 5, ...changed }));
			expect(verdict).toMatchObject({ first: "other", asks: [], mirror: { awaits: null, files: [] } });
			const mirror = verdict?.mirror as QuickMirror;
			// The state as it is, and what is typed next is typed on it.
			expect(mirror.to).toBe("chosen" in changed ? changed.chosen : "lead");
			expect(mirror.body).toBe(changed.body ?? changed.draft?.body ?? "");
			expect(mirrorUnanswered(mirror)).toBe(false);
			expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 5 });
		}
		// What is typed after such an answer stays as typed again, and the main
		// window is followed once it has it.
		let mirror = take(typed, answer(2, { rev: 5, body: "New words" }));
		mirror = mirrorWrite(mirror, "New words, more");
		expect(take(mirror, answer(2, { rev: 6, body: "New words" })).body).toBe("New words, more");
		expect(take(mirror, answer(2, { rev: 6, body: "From Work", applied: { from: "box-1", seq: 2 } })).body).toBe("From Work");
	});

	it("shows the answer as it is where nothing was typed, and waits for no edit of the showing before that was never answered", () => {
		const last = state({ rev: 4, body: "Old" });
		// Words the main window never answered: all of the showing before.
		let mirror = mirrorWrite(take(quickMirror("box-1"), last), "Old words of the box");
		mirror = shown(mirror, last);
		expect(mirror).toMatchObject({ to: "lead", body: "Old words of the box" });
		const verdict = mirrorState(mirror, answer(2, { rev: 5, body: "New words" }));
		expect(verdict).toMatchObject({ first: "other", asks: [], mirror: { to: "lead", body: "New words" } });
		// Later changes of the draft are followed: no answer to those old words
		// is waited for.
		expect(take(verdict?.mirror as QuickMirror, answer(2, { rev: 6, body: "Newer" })).body).toBe("Newer");
		// The same where the answer shows what the box showed.
		const same = mirrorState(mirror, answer(2, { rev: 5, body: "Old words of the box" }));
		expect(same).toMatchObject({ first: "same", asks: [], mirror: { body: "Old words of the box" } });
		expect(take(same?.mirror as QuickMirror, answer(2, { rev: 6, body: "Newer" })).body).toBe("Newer");
	});

	it("holds an Enter pressed as it came up: sent once, with the words, where the answer shows what the box showed, and not at all where it shows another draft", () => {
		const last = state({ rev: 4, body: "" });
		let mirror = shown(take(quickMirror("box-1"), last), last);
		mirror = mirrorSend(mirrorWrite(mirror, "Ship it"));
		// On its way as far as the person sees, and told to nobody yet.
		expect(mirrorAwaitsSend(mirror)).toBe(true);
		expect(mirrorUnanswered(mirror)).toBe(true);
		const sent = mirrorState(mirror, answer(2, { rev: 5, body: "" }));
		expect(sent).toMatchObject({
			first: "same",
			mirror: { body: "Ship it", awaits: { seq: 3, for: "send" } },
			asks: [{ kind: "send", seq: 3, to: "lead", body: "Ship it" }],
		});
		expect(mirrorOn(sent?.mirror as QuickMirror)).toEqual({ host: "host-1", rev: 5 });
		// A later state sends nothing again.
		expect(mirrorState(sent?.mirror as QuickMirror, answer(2, { rev: 6, body: "" }))?.asks).toEqual([]);
		// Words the person has not seen are never sent.
		const dropped = mirrorState(mirror, answer(2, { rev: 5, body: "From Work" }));
		expect(dropped).toMatchObject({ first: "other", asks: [], mirror: { body: "From Work", awaits: null } });
	});

	it("takes as a showing's answer only a state that names that showing: one still on its way from the showing before is not shown, and nothing is compared with it", () => {
		const last = state({ rev: 4, body: "Old" });
		const typed = mirrorWrite(shown(take(quickMirror("box-1"), last), last, 3), "Old, and more");
		// Sent before the box came up this time, by a main window that heard
		// no box open, or for another run of the box.
		expect(mirrorState(typed, answer(2, { rev: 5, body: "Old" }))).toBeUndefined();
		expect(mirrorState(typed, state({ rev: 5, body: "Old" }))).toBeUndefined();
		expect(mirrorState(typed, state({ rev: 5, body: "Old", opening: { from: "box-2", count: 3 } }))).toBeUndefined();
		expect(mirrorState(typed, answer(2, { rev: 5, body: "Changed since" }))).toBeUndefined();
		// Its own answer, though a state the box did not take came first.
		expect(mirrorState(typed, answer(3, { rev: 6, body: "Old" }))).toMatchObject({
			first: "same",
			asks: [{ kind: "write", seq: 2, to: "lead", body: "Old, and more" }],
		});
	});

	it("shows words that were on their way when it was last shown as gone, with their files and reply: the main window hides the box once they went, and what is typed next stands", () => {
		const file = { id: "file-1", fileName: "a.txt", mediaType: "text/plain", bytes: 4 };
		const quote = { is: "words" as const, name: "lead", words: "Why?" };
		const written = state({ rev: 4, draft: { body: "Ship it", files: [file], sending: false, quote } });
		const going = state({ rev: 5, draft: { body: "Ship it", files: [file], sending: true, quote }, applied: { from: "box-1", seq: 1 } });
		const gone = { body: "", files: [], sending: false };
		// The Send was not answered before the box hid, or it was, as going.
		const unanswered = mirrorSend(take(quickMirror("box-1"), written));
		const answered = take(unanswered, going);
		for (const [mirror, last] of [
			[unanswered, written],
			[answered, going],
		] as const) {
			const up = mirrorShown(mirror, last, 2);
			expect(up.mirror).toMatchObject({ to: "lead", body: "", files: [], awaits: null });
			expect(up.state).toMatchObject({ chosen: "lead", draft: gone });
			expect(mirrorWaits(up.mirror)).toBe(false);
			const typed = mirrorWrite(up.mirror, "Next");
			expect(mirrorState(typed, answer(2, { rev: 6, body: "" }))).toMatchObject({
				first: "same",
				asks: [{ kind: "write", to: "lead", body: "Next" }],
			});
			// It did not go after all: the draft is shown, with what the main
			// window says of it, and nothing typed on the empty field is written.
			const kept = { body: "Ship it", files: [file], sending: false, quote, notice: { reason: "denied" } };
			expect(mirrorState(typed, answer(2, { rev: 6, draft: kept }))).toMatchObject({
				first: "other",
				asks: [],
				mirror: { body: "Ship it" },
			});
		}
		// Words not on their way are shown as they were left.
		expect(mirrorShown(take(quickMirror("box-1"), written), written, 2)).toMatchObject({
			mirror: { body: "Ship it" },
			state: written,
		});
	});

	it("counts a choice of the showing before as made, and lets one made as the box comes up stand until the main window answers it", () => {
		const last = state({ rev: 4, body: "For the lead" });
		let mirror = mirrorChoose(take(quickMirror("box-1"), last), "ray");
		mirror = shown(mirror, last);
		expect(mirror).toMatchObject({ to: "ray", body: "", awaits: null });
		expect(take(mirror, answer(2, { rev: 5, chosen: "ray", body: "For Ray" }))).toMatchObject({ to: "ray", body: "For Ray" });
		// Chosen before this showing's answer came: the answer, sent before the
		// main window heard of it, does not take the choice back.
		mirror = mirrorChoose(shown(take(quickMirror("box-1"), last), last), "ray");
		const verdict = mirrorState(mirror, answer(2, { rev: 5, body: "For the lead" }));
		// What was done since the choice was done for the chosen one.
		expect(verdict?.first).toBe("same");
		mirror = verdict?.mirror as QuickMirror;
		expect(mirror).toMatchObject({ to: "ray", body: "" });
		expect(mirrorUnanswered(mirror)).toBe(false);
		expect(mirrorWaits(mirror)).toBe(true);
		mirror = take(mirror, answer(2, { rev: 6, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq: 1 } }));
		expect(mirror).toMatchObject({ to: "ray", body: "For Ray", awaits: null });
	});

	it("puts what is typed in a box shown again for one just chosen after the draft the answer tells, which the box had never seen, and sends nothing for an Enter of then", () => {
		const last = state({ rev: 4, body: "For the lead" });
		// Chosen, typed for and left before the main window answered.
		let mirror = mirrorChoose(take(quickMirror("box-1"), last), "ray");
		mirror = mirrorLeaves(mirrorWrite(mirror, "Deploy at 5")).mirror;
		mirror = shown(mirror, last);
		expect(mirror).toMatchObject({ to: "ray", body: "", awaits: null });
		// No Send goes of words typed on a draft the box has not seen.
		expect(mirrorWaits(mirror)).toBe(true);
		const ray = answer(2, { rev: 5, chosen: "ray", body: "For Ray\nDeploy at 5", applied: { from: "box-1", seq: 2 } });
		// Nothing typed: the answer is shown as it is, and nothing is told.
		expect(mirrorState(mirror, ray)).toMatchObject({
			first: "same",
			asks: [],
			mirror: { body: "For Ray\nDeploy at 5", awaits: null },
		});
		// Typed on the empty field: after the draft, as typed on that state.
		const typed = mirrorState(mirrorWrite(mirror, "and tag it"), ray);
		expect(typed?.asks).toEqual([{ kind: "write", seq: 4, to: "ray", body: "For Ray\nDeploy at 5\nand tag it" }]);
		expect(typed?.mirror).toMatchObject({ body: "For Ray\nDeploy at 5\nand tag it", awaits: null });
		expect(typed && mirrorOn(typed.mirror)).toEqual({ host: "host-1", rev: 5 });
		// An Enter of then is no Send of words the person had not seen.
		const entered = mirrorState(mirrorSend(mirrorWrite(mirror, "and tag it")), ray);
		expect(entered?.asks).toEqual([{ kind: "write", seq: 5, to: "ray", body: "For Ray\nDeploy at 5\nand tag it" }]);
		expect(entered && mirrorWaits(entered.mirror)).toBe(false);
		// Another is chosen by then: the state as it is.
		expect(mirrorState(mirrorWrite(mirror, "and tag it"), answer(2, { rev: 5, body: "For the lead" }))).toMatchObject({
			first: "other",
			asks: [],
			mirror: { to: "lead", body: "For the lead" },
		});
	});

	it("writes nothing over a draft the box chose away from and back to as it came up, then hid and was shown again: it had not seen that draft since", () => {
		const last = state({ rev: 4, body: "Old words" });
		let mirror = shown(take(quickMirror("box-1"), last), last);
		mirror = mirrorChoose(mirrorChoose(mirror, "ray"), "lead");
		// Hidden before the main window answered, and shown again.
		mirror = shown(mirror, last, 3);
		expect(mirror).toMatchObject({ to: "lead", body: "", awaits: null });
		const verdict = mirrorState(mirror, answer(3, { rev: 5, body: "Old words", applied: { from: "box-1", seq: 2 } }));
		expect(verdict?.asks).toEqual([]);
		expect(verdict?.mirror).toMatchObject({ to: "lead", body: "Old words", awaits: null });
	});

	it("keeps what was typed in a showing that was never answered for the next one, on what the box showed when the first began; not its Send or its file", () => {
		const last = state({ rev: 4, body: "Old" });
		let mirror = shown(take(quickMirror("box-1"), last), last);
		mirror = mirrorWrite(mirror, "Old, and more");
		mirror = mirrorAttach(mirror, [{ fileName: "a.txt", mediaType: "text/plain", bytes: 4 }]).mirror;
		mirror = mirrorSend(mirror);
		// Hidden before the main window answered, and shown again.
		mirror = shown(mirror, last, 3);
		expect(mirror).toMatchObject({ to: "lead", body: "Old, and more", files: [], awaits: null });
		expect(mirrorUnanswered(mirror)).toBe(true);
		// The first showing's answer comes late: it is not this one's.
		expect(mirrorState(mirror, answer(2, { rev: 5, body: "Old" }))).toBeUndefined();
		expect(mirrorState(mirror, answer(3, { rev: 6, body: "Old" }))).toMatchObject({
			first: "same",
			mirror: { body: "Old, and more", awaits: null },
			asks: [{ kind: "write", to: "lead", body: "Old, and more" }],
		});
		expect(mirrorState(mirror, answer(3, { rev: 6, body: "Changed since" }))).toMatchObject({
			first: "other",
			asks: [],
			mirror: { body: "Changed since" },
		});
	});

	it("keeps a file added as it came up for the main window's answer to it, and none the showing before left", () => {
		const last = state({ rev: 4, body: "Old" });
		// One the last showing added and never heard of again: in the draft.
		let mirror = mirrorAttach(take(quickMirror("box-1"), last), [{ fileName: "old.txt", mediaType: "text/plain", bytes: 3 }]).mirror;
		mirror = shown(mirror, last);
		mirror = mirrorAttach(mirror, [{ fileName: "new.txt", mediaType: "text/plain", bytes: 4 }]).mirror;
		const old = { id: "box-1:1:0", fileName: "old.txt", mediaType: "text/plain", bytes: 3 };
		const verdict = mirrorState(mirror, answer(2, { rev: 5, draft: { body: "Old", files: [old], sending: false } }));
		expect(verdict?.first).toBe("same");
		expect(verdict?.mirror.files.map((each) => each.fileName)).toEqual(["new.txt"]);
		// The draft never took the old one: not what the box showed.
		expect(mirrorState(mirror, answer(2, { rev: 5, body: "Old" }))).toMatchObject({ first: "other", mirror: { files: [] } });
	});

	it("shows nobody chosen and no words where a showing's first state has none, also words it kept with nobody to go to", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship" }));
		mirror = mirrorWrite(mirror, "Ship it");
		const gone = state({ rev: 2, chosen: null, draft: null, applied: { from: "box-1", seq: 1, unwritten: true } });
		mirror = take(mirror, gone);
		expect(mirror).toMatchObject({ to: null, body: "Ship it" });
		mirror = take(shown(mirror, gone), answer(2, { ...gone, rev: 3 }));
		expect(mirror).toMatchObject({ to: null, body: "", awaits: null });
		// A state no newer than one taken still answers no showing.
		expect(mirrorState(shown(mirror, gone, 3), answer(3, { ...gone, rev: 3 }))).toBeUndefined();
	});

	it("waits for a choice to be applied, with no words of another's meanwhile", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "For the lead" }));
		mirror = mirrorChoose(mirror, "ray");
		expect(mirror).toMatchObject({ to: "ray", body: "" });
		expect(mirrorWaits(mirror)).toBe(true);
		expect(mirrorAwaitsSend(mirror)).toBe(false);
		mirror = take(mirror, state({ rev: 2, body: "For the lead" }));
		expect(mirror).toMatchObject({ to: "ray", body: "" });
		mirror = take(mirror, state({ rev: 3, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq: 1 } }));
		expect(mirror).toMatchObject({ to: "ray", body: "For Ray" });
		expect(mirrorWaits(mirror)).toBe(false);
	});

	it("keeps what is typed while a choice waits for its answer, tells none of it, then writes it once after what the chosen one's draft holds", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "For the lead" }));
		mirror = mirrorChoose(mirror, "ray");
		expect(mirrorChoosing(mirror)).toBe(true);
		mirror = mirrorWrite(mirror, "He");
		mirror = mirrorWrite(mirror, "Hello");
		// A state from before the choice was applied: the words stay as typed,
		// and nothing is told.
		const before = mirrorState(mirror, state({ rev: 2, body: "For the lead" }));
		expect(before?.asks).toEqual([]);
		mirror = before?.mirror ?? mirror;
		expect(mirror).toMatchObject({ to: "ray", body: "Hello" });
		expect(mirrorChoosing(mirror)).toBe(true);

		// Ray's draft was empty: the words are it, written as typed on the
		// state that said so.
		const ray = (body: string, seq: number, rev = 3) => state({ rev, chosen: "ray", body, applied: { from: "box-1", seq } });
		const empty = mirrorState(mirror, ray("", 1));
		// They are numbered only now that they are told.
		expect(empty?.asks).toEqual([{ kind: "write", seq: 2, to: "ray", body: "Hello" }]);
		expect(empty?.mirror).toMatchObject({ to: "ray", body: "Hello", awaits: null, seq: 2 });
		expect(empty && mirrorOn(empty.mirror)).toEqual({ host: "host-1", rev: 3 });

		// Ray's draft held words: they stay, and what was typed follows them
		// on a line of its own.
		const kept = mirrorState(mirror, ray("For Ray", 1));
		expect(kept?.asks).toEqual([{ kind: "write", seq: 2, to: "ray", body: "For Ray\nHello" }]);
		expect(kept?.mirror).toMatchObject({ to: "ray", body: "For Ray\nHello", awaits: null });
		expect(mirrorState(mirror, ray("For Ray\n", 1))?.mirror.body).toBe("For Ray\nHello");

		// Until the main window applied that write, an echo of the draft
		// before it takes nothing back; then the box follows it again.
		mirror = take(kept?.mirror ?? mirror, ray("For Ray", 1, 4));
		expect(mirror.body).toBe("For Ray\nHello");
		expect(mirrorWaits(mirror)).toBe(false);
		mirror = take(mirror, ray("For Ray\nHello now", 2, 5));
		expect(mirror.body).toBe("For Ray\nHello now");
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 5 });
	});

	it("shows the state as it is where a choice was not taken, whatever was typed meanwhile, and waits for none of those words", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "For the lead" }));
		mirror = mirrorChoose(mirror, "ray");
		mirror = mirrorWrite(mirror, "Hello");
		const refused = mirrorState(mirror, state({ rev: 2, body: "For the lead", applied: { from: "box-1", seq: 1 } }));
		expect(refused?.asks).toEqual([]);
		expect(refused?.mirror).toMatchObject({ to: "lead", body: "For the lead", awaits: null });
		// The words were no edit the main window could answer: its next state
		// is followed like any other.
		const later = state({ rev: 3, body: "For the lead, and more", applied: { from: "box-1", seq: 1 } });
		expect(take(refused?.mirror ?? mirror, later)).toMatchObject({ to: "lead", body: "For the lead, and more" });
	});

	it("waits for no words that were typed and taken away again while a choice waited: the answer shows the chosen one's draft", () => {
		let mirror = mirrorChoose(take(quickMirror("box-1"), state({ body: "For the lead" })), "ray");
		mirror = mirrorWrite(mirrorWrite(mirror, "H"), "");
		const verdict = mirrorState(mirror, state({ rev: 2, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq: 1 } }));
		expect(verdict?.asks).toEqual([]);
		expect(verdict?.mirror).toMatchObject({ to: "ray", body: "For Ray", awaits: null });
		// Nor for spaces alone, which are nothing to keep.
		const spaces = mirrorState(mirrorWrite(mirror, "  "), state({ rev: 2, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq: 1 } }));
		expect(spaces).toMatchObject({ asks: [], mirror: { body: "For Ray", awaits: null } });
	});

	it("takes along the words typed for the one just chosen as the person turns from that one before the main window answered: told to go after whatever that draft holds, and the field empty until it shows them there", () => {
		let mirror = mirrorChoose(take(quickMirror("box-1"), state({ body: "For the lead" })), "ray");
		// Nothing typed, nothing to take along.
		expect(mirrorLeaves(mirror)).toEqual({ mirror });
		mirror = mirrorWrite(mirror, "Hello");
		const left = mirrorLeaves(mirror);
		expect(left.ask).toEqual({ kind: "write", seq: 2, to: "ray", body: "Hello", after: true });
		expect(left.mirror).toMatchObject({ to: "ray", body: "", seq: 2, awaits: { seq: 2, for: "choice" } });
		// The answer to the choice alone is not yet the draft with the words.
		const ray = (body: string, seq: number, rev: number) => state({ rev, chosen: "ray", body, applied: { from: "box-1", seq } });
		mirror = take(left.mirror, ray("For Ray", 1, 2));
		expect(mirror).toMatchObject({ body: "" });
		expect(mirrorWaits(mirror)).toBe(true);
		// What is typed meanwhile goes after the draft that took them.
		const more = mirrorState(mirrorWrite(mirror, "again"), ray("For Ray\nHello", 2, 3));
		expect(more?.asks).toEqual([{ kind: "write", seq: 3, to: "ray", body: "For Ray\nHello\nagain" }]);
		mirror = take(mirror, ray("For Ray\nHello", 2, 3));
		expect(mirror).toMatchObject({ body: "For Ray\nHello", awaits: null });
		// Words typed on a draft the box was told of leave by their own write.
		expect(mirrorLeaves(mirrorWrite(mirror, "For Ray\nHello there")).ask).toBeUndefined();
	});

	it("takes along what was typed in a box shown again for one just chosen as the person chooses another before its answer; hidden, the box keeps it for its next showing", () => {
		const last = state({ rev: 4, body: "For the lead" });
		let mirror = shown(mirrorChoose(take(quickMirror("box-1"), last), "ray"), last);
		// Nothing typed, nothing to take along.
		expect(mirrorLeaves(mirror, true)).toEqual({ mirror });
		mirror = mirrorWrite(mirror, "Deploy at 5");
		expect(mirrorLeaves(mirror)).toEqual({ mirror });
		const left = mirrorLeaves(mirror, true);
		expect(left.ask).toEqual({ kind: "write", seq: 3, to: "ray", body: "Deploy at 5", after: true });
		expect(left.mirror).toMatchObject({ to: "ray", body: "" });
		// The other is chosen, and the showing's answer shows that one's draft.
		mirror = mirrorChoose(left.mirror, "lead");
		const answered = mirrorState(mirror, answer(2, { rev: 5, body: "For the lead", applied: { from: "box-1", seq: 4 } }));
		expect(answered).toMatchObject({ asks: [], mirror: { to: "lead", body: "For the lead", awaits: null } });
		// A box shown for a draft it has seen writes its words as any other.
		const seen = mirrorWrite(shown(take(quickMirror("box-1"), last), last), "For the lead, now");
		expect(mirrorLeaves(seen, true)).toEqual({ mirror: seen });
	});

	it("tells what was done for one chosen as the box came up once the showing is answered, as done on that state: a file added then is not waited for unheard", () => {
		const last = state({ rev: 4, body: "For the lead" });
		let mirror = mirrorChoose(shown(take(quickMirror("box-1"), last), last), "ray");
		mirror = mirrorAttach(mirror, [{ fileName: "a.txt", mediaType: "text/plain", bytes: 4 }]).mirror;
		// The showing's answer, sent before the main window heard the choice.
		const verdict = mirrorState(mirror, answer(2, { rev: 5, body: "For the lead" }));
		expect(verdict?.first).toBe("same");
		expect(verdict?.asks).toEqual([]);
		mirror = verdict?.mirror as QuickMirror;
		expect(mirror).toMatchObject({ to: "ray", body: "", files: [{ fileName: "a.txt" }] });
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 5 });
		// The attach answered: the box follows the chosen one's draft.
		mirror = take(mirror, answer(2, { rev: 6, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq: 2 } }));
		expect(mirror).toMatchObject({ to: "ray", body: "For Ray", files: [], awaits: null });
	});

	it("keeps a file added while a choice waits beside the words typed then, and waits as before where only a file was added", () => {
		const chosen = mirrorChoose(take(quickMirror("box-1"), state({})), "ray");
		const added = mirrorAttach(chosen, [{ fileName: "a.txt", mediaType: "text/plain", bytes: 4 }]).mirror;
		const ray = (seq: number, rev: number) => state({ rev, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq } });
		// The file alone: the choice applied and the attach not yet, the box
		// still waits, with no words of its own to write.
		const alone = mirrorState(added, ray(1, 2));
		expect(alone?.asks).toEqual([]);
		expect(alone?.mirror).toMatchObject({ body: "", files: [{ fileName: "a.txt" }] });
		expect(take(alone?.mirror ?? added, ray(2, 3))).toMatchObject({ body: "For Ray", files: [], awaits: null });
		// With words: they go after Ray's, and the file stays shown until the
		// main window answered for it.
		const typed = mirrorState(mirrorWrite(added, "Hello"), ray(1, 2));
		expect(typed?.asks).toEqual([{ kind: "write", seq: 3, to: "ray", body: "For Ray\nHello" }]);
		expect(typed?.mirror).toMatchObject({ body: "For Ray\nHello", files: [{ fileName: "a.txt" }] });
	});

	it("waits for a Send to be taken in hand", () => {
		let mirror = mirrorWrite(quickMirror("box-1"), "Ship it");
		mirror = mirrorSend(mirror);
		expect(mirrorAwaitsSend(mirror)).toBe(true);
		mirror = take(mirror, state({ body: "Ship it", applied: { from: "box-1", seq: 2 } }));
		expect(mirrorWaits(mirror)).toBe(false);
	});

	it("follows a draft that took none of its last words, so they are never written later over what it became", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship it" }));
		mirror = mirrorWrite(mirror, "Ship it now");
		// Another surface is sending that draft: it took no edit, and the main
		// window answers with the draft as it stands.
		const sending = { body: "Ship it", files: [], sending: true };
		mirror = take(mirror, state({ rev: 2, draft: sending, applied: { from: "box-1", seq: 1 } }));
		expect(mirror).toMatchObject({ to: "lead", body: "Ship it" });
		// It went, and the draft is clear: so is the box, with nothing to send again.
		mirror = take(mirror, state({ rev: 3, body: "", applied: { from: "box-1", seq: 1 } }));
		expect(mirror).toMatchObject({ to: "lead", body: "" });
	});

	it("takes the draft as it stands at once where the main window wrote none of its words for another's change, though the person typed on, and waits for nothing it told before that", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship" }));
		mirror = mirrorWrite(mirror, "Ship it");
		mirror = mirrorWrite(mirror, "Ship it now");
		// Another's words alone, while the box is ahead: not taken.
		mirror = take(mirror, state({ rev: 2, body: "Kept\nShip" }));
		expect(mirror.body).toBe("Ship it now");
		// The answer to the first words says none of them were written.
		mirror = take(mirror, state({ rev: 3, body: "Kept\nShip", applied: { from: "box-1", seq: 1, refused: true } }));
		expect(mirror).toMatchObject({ body: "Kept\nShip", awaits: null });
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 3 });
		// Typed on from there. The answer to the second words, told before the
		// box took the draft, changes nothing; the answer to these is followed.
		mirror = mirrorWrite(mirror, "Kept\nShip it");
		mirror = take(mirror, state({ rev: 4, body: "Kept\nShip", applied: { from: "box-1", seq: 2, refused: true } }));
		expect(mirror.body).toBe("Kept\nShip it");
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 3 });
		mirror = take(mirror, state({ rev: 5, body: "Kept\nShip it", applied: { from: "box-1", seq: 3 } }));
		expect(mirror.body).toBe("Kept\nShip it");
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 5 });

		// While a choice waits, such an answer to older words ends nothing:
		// the choice's own answer says what the box shows.
		let chosen = mirrorChoose(mirrorWrite(take(quickMirror("box-1"), state({ body: "Ship" })), "Ship it"), "ray");
		chosen = take(chosen, state({ rev: 2, body: "Kept\nShip", applied: { from: "box-1", seq: 1, refused: true } }));
		expect(chosen).toMatchObject({ to: "ray", body: "" });
		expect(mirrorChoosing(chosen)).toBe(true);
	});

	it("is done with a Send the main window refused once it showed the draft: a later state that still says so takes nothing typed since", () => {
		let mirror = take(quickMirror("box-1"), state({}));
		mirror = mirrorSend(mirrorWrite(mirror, "Ship"));
		// Another's words by then: not taken while the Send waits.
		mirror = take(mirror, state({ rev: 2, body: "Kept" }));
		expect(mirror.body).toBe("Ship");
		const refused = { from: "box-1", seq: 2, refused: true as const };
		mirror = take(mirror, state({ rev: 3, body: "Kept", applied: refused }));
		expect(mirror).toMatchObject({ body: "Kept", awaits: null });
		// Typed on that draft. The main window says something else before it
		// hears of it, its last answer still on the state.
		mirror = mirrorWrite(mirror, "Kept!");
		mirror = take(mirror, state({ rev: 4, body: "Kept", applied: refused }));
		expect(mirror.body).toBe("Kept!");
		mirror = take(mirror, state({ rev: 5, body: "Kept!", applied: { from: "box-1", seq: 3 } }));
		expect(mirror.body).toBe("Kept!");
		expect(mirrorOn(mirror)).toEqual({ host: "host-1", rev: 5 });
	});

	it("keeps words typed on where the main window refused older ones and their recipient is gone by the same state: they stay with nobody chosen", () => {
		let mirror = take(quickMirror("box-1"), state({}));
		mirror = mirrorWrite(mirrorWrite(mirror, "a"), "ab");
		const gone = { chosen: null, draft: null };
		mirror = take(mirror, state({ rev: 2, ...gone, applied: { from: "box-1", seq: 1, refused: true } }));
		expect(mirror).toMatchObject({ to: "lead", body: "ab" });
		mirror = take(mirror, state({ rev: 3, ...gone, applied: { from: "box-1", seq: 2, unwritten: true } }));
		expect(mirror).toMatchObject({ to: null, body: "ab" });
	});

	it("keeps no words of its own while their recipient stays chosen, whatever the main window says of them", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship it" }));
		mirror = mirrorWrite(mirror, "Ship it now");
		mirror = take(mirror, state({ rev: 2, body: "", applied: { from: "box-1", seq: 1, unwritten: true } }));
		expect(mirror).toMatchObject({ to: "lead", body: "" });
	});

	it("ends a Send whose words the draft could not take, and shows the draft", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship" }));
		mirror = mirrorSend(mirrorWrite(mirror, "Ship it"));
		expect(mirrorAwaitsSend(mirror)).toBe(true);
		mirror = take(mirror, state({ rev: 2, draft: { body: "Ship", files: [], sending: false, readOnly: true }, applied: { from: "box-1", seq: 2 } }));
		expect(mirrorWaits(mirror)).toBe(false);
		expect(mirror).toMatchObject({ to: "lead", body: "Ship" });
	});

	it("shows words that have nobody to go to once theirs is gone, for as long as nobody is chosen", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship" }));
		mirror = mirrorWrite(mirror, "Ship it");
		// The main window no longer writes to them here, and had nobody to keep
		// the words for.
		const gone = { chosen: null, draft: null, applied: { from: "box-1", seq: 1, unwritten: true as const } };
		mirror = take(mirror, state({ rev: 2, ...gone }));
		expect(mirror).toMatchObject({ to: null, body: "Ship it" });
		// Said again with every later state, until the person picks someone.
		mirror = take(mirror, state({ rev: 3, ...gone }));
		expect(mirror).toMatchObject({ to: null, body: "Ship it" });
		// Words another run of the box left with nobody are not this one's.
		let others = take(quickMirror("box-2"), state({ body: "From Work" }));
		others = take(others, state({ rev: 3, ...gone }));
		expect(others).toMatchObject({ to: null, body: "" });
		// The person picks someone: the words shown are that one's own draft
		// from then on, and nothing of the kept words goes with the choice.
		mirror = mirrorChoose(mirror, "lead");
		expect(mirror).toMatchObject({ to: "lead", body: "" });
		mirror = take(mirror, state({ rev: 4, body: "Lead's own", applied: { from: "box-1", seq: 2 } }));
		expect(mirror).toMatchObject({ to: "lead", body: "Lead's own" });
	});

	it("ends a Send of words whose recipient is gone, and keeps them with nobody to go to", () => {
		let mirror = take(quickMirror("box-1"), state({ body: "Ship" }));
		mirror = mirrorSend(mirrorWrite(mirror, "Ship it"));
		mirror = take(mirror, state({ rev: 2, chosen: null, draft: null, applied: { from: "box-1", seq: 2, unwritten: true } }));
		// Nothing is on its way: the person can pick someone.
		expect(mirrorWaits(mirror)).toBe(false);
		expect(mirror).toMatchObject({ to: null, body: "Ship it" });
	});

	it("does not take an edit of another run of the box for its own", () => {
		let mirror = mirrorWrite(quickMirror("box-2"), "Mine");
		mirror = take(mirror, state({ body: "Theirs", applied: { from: "box-1", seq: 7 } }));
		expect(mirror.body).toBe("Mine");
	});

	it("shows a file it added until the main window answered for that attach", () => {
		let mirror = take(quickMirror("box-1"), state({}));
		const added = mirrorAttach(mirror, [{ fileName: "a.txt", mediaType: "text/plain", bytes: 4 }]);
		expect(added).toMatchObject({ seq: 1, ids: ["box-1:1:0"] });
		mirror = added.mirror;
		expect(mirror.files.map((file) => file.id)).toEqual(["box-1:1:0"]);
		mirror = take(mirror, state({ rev: 2 }));
		expect(mirror.files).toHaveLength(1);
		mirror = take(mirror, state({ rev: 3, applied: { from: "box-1", seq: 1 } }));
		expect(mirror.files).toEqual([]);
		expect(mirrorDetach(added.mirror, "box-1:1:0").files).toEqual([]);
	});
});

describe("a main window that started again", () => {
	const typed = (words: string) => mirrorWrite(take(quickMirror("box-1"), state({ rev: 9 })), words);
	const restarted = (more: Partial<QuickMessageState> = {}) =>
		state({ host: "host-2", rev: 1, chosen: null, draft: null, applied: { from: "", seq: 0 }, ...more });

	it("keeps the words it lost, and gives them back for the recipient shown", () => {
		const verdict = mirrorState(typed("Unsaid"), restarted());
		expect(verdict?.mirror).toMatchObject({ host: "host-2", rev: 1, to: "lead", body: "Unsaid", seq: 3 });
		// Given to the new one on the state that showed it is new.
		expect(mirrorOn(verdict?.mirror as QuickMirror)).toEqual({ host: "host-2", rev: 1 });
		expect(verdict?.asks).toEqual([
			{ kind: "choose", seq: 2, id: "lead" },
			{ kind: "write", seq: 3, to: "lead", body: "Unsaid" },
		]);
		// Its answer to them is taken as any other.
		const answered = take(
			verdict?.mirror as QuickMirror,
			restarted({ rev: 2, chosen: "lead", draft: { body: "Unsaid", files: [], sending: false }, applied: { from: "box-1", seq: 3 } }),
		);
		expect(answered).toMatchObject({ to: "lead", body: "Unsaid" });
	});

	it("gives no words to a main window that started while the box was hidden: its first state is shown as it is", () => {
		const up = shown(typed("Unsaid"), state({ rev: 9 }));
		const opening = { from: "box-1", count: 2 };
		const verdict = mirrorState(
			up,
			restarted({ opening, chosen: "lead", draft: { body: "From Work", files: [], sending: false } }),
		);
		expect(verdict).toEqual({
			mirror: expect.objectContaining({ host: "host-2", to: "lead", body: "From Work" }),
			asks: [],
			first: "other",
		});
		expect(mirrorOn(verdict?.mirror as QuickMirror)).toEqual({ host: "host-2", rev: 1 });
		expect(mirrorState(up, restarted({ opening }))).toEqual({
			mirror: expect.objectContaining({ to: null, body: "" }),
			asks: [],
			first: "other",
		});
	});

	it("takes the new one's recipient and words when it shows none", () => {
		const verdict = mirrorState(
			typed(""),
			restarted({ chosen: "lead", draft: { body: "From Work", files: [], sending: false } }),
		);
		expect(verdict).toEqual({ mirror: expect.objectContaining({ to: "lead", body: "From Work" }), asks: [] });
	});

	it("stops waiting for a Send the new one never got, keeping its words and sending nothing", () => {
		const sent = mirrorSend(typed("Ship it"));
		expect(mirrorAwaitsSend(sent)).toBe(true);
		const verdict = mirrorState(sent, restarted());
		expect(verdict?.mirror).toMatchObject({ body: "Ship it", awaits: null });
		expect(verdict?.asks.map((ask) => ask.kind)).toEqual(["choose", "write"]);
	});

	it("keeps the words with nobody chosen when their recipient is not listed, or only Work writes to it", () => {
		for (const recipients of [[], [{ ...docs, id: "lead" }]]) {
			const verdict = mirrorState(typed("Unsaid"), restarted({ recipients }));
			expect(verdict).toEqual({ mirror: expect.objectContaining({ to: null, body: "Unsaid" }), asks: [] });
		}
	});
});
