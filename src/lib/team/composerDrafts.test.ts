import { afterEach, describe, expect, it } from "vitest";
import { draftAt, draftPlace, useComposerDrafts, writeFirstPlace } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamDraftFile } from "@/lib/team/teamModel";

afterEach(() => {
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
});

describe("useComposerDrafts.move", () => {
	const from = writeFirstPlace("server-1", "agent-docs");
	const to = draftPlace(conversationKey("org-server", "cnv-docs"));

	it("moves an unsent draft with words and files into an empty destination", () => {
		const file: TeamDraftFile = { fileName: "shot.png", mediaType: "image/png", bytes: 4, dataB64: "AQID" };
		useComposerDrafts.getState().change(from, () => ({ body: "Check this", files: [file] }));
		useComposerDrafts.getState().move(from, to);
		expect(useComposerDrafts.getState().drafts.has(from)).toBe(false);
		expect(draftAt(useComposerDrafts.getState(), to)).toMatchObject({
			body: "Check this",
			files: [file],
			sending: false,
		});
	});

	it("leaves a draft behind when sending, when a notice is present, or when destination already has a draft", () => {
		useComposerDrafts.getState().change(from, () => ({ body: "First", sending: true }));
		useComposerDrafts.getState().move(from, to);
		expect(draftAt(useComposerDrafts.getState(), from).body).toBe("First");
		expect(useComposerDrafts.getState().drafts.has(to)).toBe(false);

		useComposerDrafts.getState().change(from, () => ({
			body: "Failed send",
			sending: false,
			notice: { reason: "denied" },
		}));
		useComposerDrafts.getState().move(from, to);
		expect(draftAt(useComposerDrafts.getState(), from).body).toBe("Failed send");
		expect(useComposerDrafts.getState().drafts.has(to)).toBe(false);

		useComposerDrafts.getState().change(from, () => ({ body: "Unsent", notice: undefined }));
		useComposerDrafts.getState().change(to, () => ({ body: "Existing" }));
		useComposerDrafts.getState().move(from, to);
		expect(draftAt(useComposerDrafts.getState(), from).body).toBe("Unsent");
		expect(draftAt(useComposerDrafts.getState(), to).body).toBe("Existing");
	});
});
