import { describe, expect, it } from "vitest";
import {
	mirrorChoose,
	mirrorSend,
	mirrorState,
	mirrorWaits,
	mirrorWrite,
	quickMirror,
} from "@/lib/quickMessage/quickMessageMirror";
import type { QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";

const state = (more: Partial<QuickMessageState> & { body?: string }): QuickMessageState => {
	const { body = "", ...rest } = more;
	return {
		host: "host-1",
		rev: 1,
		recipients: [],
		chosen: "lead",
		draft: { body, files: [], sending: false },
		applied: { from: "box-1", seq: 0 },
		...rest,
	};
};

describe("the quick message box's words", () => {
	it("takes the main window's words and recipient before anything is typed", () => {
		const mirror = mirrorState(quickMirror("box-1"), state({ body: "From Work" }));
		expect(mirror).toMatchObject({ to: "lead", body: "From Work", rev: 1 });
	});

	it("keeps what is typed while its edits are on their way, then follows the main window", () => {
		let mirror = mirrorState(quickMirror("box-1"), state({ body: "" })) ?? quickMirror("box-1");
		mirror = mirrorWrite(mirror, "Sh");
		mirror = mirrorWrite(mirror, "Ship");
		// An echo of the first edit: the words typed since stay.
		mirror = mirrorState(mirror, state({ rev: 2, body: "Sh", applied: { from: "box-1", seq: 1 } })) ?? mirror;
		expect(mirror.body).toBe("Ship");
		// Every edit applied: words written in Work since are taken.
		mirror = mirrorState(mirror, state({ rev: 3, body: "Ship it", applied: { from: "box-1", seq: 2 } })) ?? mirror;
		expect(mirror.body).toBe("Ship it");
	});

	it("drops a state older than one taken", () => {
		const mirror = mirrorState(quickMirror("box-1"), state({ rev: 5, body: "New" }));
		expect(mirror && mirrorState(mirror, state({ rev: 4, body: "Old" }))).toBeUndefined();
	});

	it("takes the words of a main window that started again", () => {
		let mirror = mirrorState(quickMirror("box-1"), state({ rev: 9 })) ?? quickMirror("box-1");
		mirror = mirrorWrite(mirror, "Unsaid");
		mirror = mirrorState(mirror, state({ host: "host-2", rev: 1, body: "", applied: { from: "", seq: 0 } })) ?? mirror;
		expect(mirror).toMatchObject({ host: "host-2", rev: 1, body: "" });
	});

	it("waits for a choice to be applied, with no words of another's meanwhile", () => {
		let mirror = mirrorState(quickMirror("box-1"), state({ body: "For the lead" })) ?? quickMirror("box-1");
		mirror = mirrorChoose(mirror, "ray");
		expect(mirror).toMatchObject({ to: "ray", body: "" });
		expect(mirrorWaits(mirror)).toBe(true);
		mirror = mirrorState(mirror, state({ rev: 2, body: "For the lead" })) ?? mirror;
		expect(mirror).toMatchObject({ to: "ray", body: "" });
		mirror =
			mirrorState(mirror, state({ rev: 3, chosen: "ray", body: "For Ray", applied: { from: "box-1", seq: 1 } })) ??
			mirror;
		expect(mirror).toMatchObject({ to: "ray", body: "For Ray" });
		expect(mirrorWaits(mirror)).toBe(false);
	});

	it("waits for a Send to be taken in hand", () => {
		let mirror = mirrorWrite(quickMirror("box-1"), "Ship it");
		mirror = mirrorSend(mirror);
		expect(mirrorWaits(mirror)).toBe(true);
		mirror =
			mirrorState(mirror, state({ body: "Ship it", applied: { from: "box-1", seq: 2 } })) ?? mirror;
		expect(mirrorWaits(mirror)).toBe(false);
	});

	it("does not take an edit of another run of the box for its own", () => {
		let mirror = mirrorWrite(quickMirror("box-2"), "Mine");
		mirror = mirrorState(mirror, state({ body: "Theirs", applied: { from: "box-1", seq: 7 } })) ?? mirror;
		expect(mirror.body).toBe("Mine");
	});
});
