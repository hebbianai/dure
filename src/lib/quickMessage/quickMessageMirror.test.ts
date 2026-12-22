import { describe, expect, it } from "vitest";
import {
	mirrorAttach,
	mirrorAwaitsSend,
	mirrorChoose,
	mirrorDetach,
	mirrorSend,
	mirrorState,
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
