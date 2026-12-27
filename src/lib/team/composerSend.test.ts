import { afterEach, describe, expect, it, vi } from "vitest";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { sendComposerDraft } from "@/lib/team/composerSend";
import { conversationKey, type TeamDraftFile, type TeamMessage, type TeamOutcome } from "@/lib/team/teamModel";

const CONVERSATION = conversationKey("org-1", "cnv-1");
const place = draftPlace(CONVERSATION);
const draft = () => draftAt(useComposerDrafts.getState(), place);
const file = (fileName: string): TeamDraftFile => ({ fileName, mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" });

const message = (seq: number, body: string): TeamMessage => ({
	id: `m-${seq}`,
	conversation: "cnv-1",
	seq,
	author: "prn-agent",
	body,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: seq,
	replies: 0,
	shownAs: "agent",
});

/** A post whose answer comes when the test says. */
function delayedPost() {
	const answers: ((outcome: TeamOutcome) => void)[] = [];
	const post = vi.fn(
		(_conversation: unknown, _draft: { body: string; answers?: number; files: readonly TeamDraftFile[] }) =>
			new Promise<TeamOutcome>((resolve) => answers.push(resolve)),
	);
	return { post, answer: (outcome: TeamOutcome) => answers.shift()?.(outcome) };
}

afterEach(() => {
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
});

describe("sendComposerDraft", () => {
	it("posts once while the first Send waits for its answer, then clears what was sent", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Ship it", files: [file("a.txt")] }));
		const { post, answer } = delayedPost();
		const first = sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [], post });
		const second = await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [], post });
		expect(second).toBeUndefined();
		expect(draft().sending).toBe(true);
		// A file brought while it went stays for the next message.
		const later = file("b.txt");
		useComposerDrafts.getState().change(place, ({ files }) => ({ files: [...files, later] }));
		answer({ taken: true });
		expect(await first).toEqual({ taken: true, kept: false });
		expect(post).toHaveBeenCalledOnce();
		expect(post.mock.calls[0]?.[1]).toMatchObject({ body: "Ship it", files: [{ fileName: "a.txt" }] });
		expect(draft()).toMatchObject({ body: "", sending: false, files: [later] });
	});

	it("keeps the words of a refused post, with why", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Ship it" }));
		const post = vi.fn(async () => ({ taken: false, notice: { reason: "denied" } }) as const);
		expect(await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [], post })).toEqual({
			taken: false,
			kept: false,
		});
		expect(draft()).toMatchObject({ body: "Ship it", sending: false, notice: { reason: "denied" } });
	});

	it("clears a post the device keeps, which is listed with why elsewhere", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Ship it" }));
		const post = vi.fn(async () => ({ taken: false, notice: { reason: "not_sent" } }) as const);
		expect(await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [], post })).toEqual({
			taken: false,
			kept: true,
		});
		expect(draft()).toMatchObject({ body: "", sending: false });
		expect(draft().notice).toBeUndefined();
	});

	it("sends nothing from an empty draft", async () => {
		const post = vi.fn();
		expect(await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [], post })).toBeUndefined();
		expect(post).not.toHaveBeenCalled();
	});

	it("replies only to a message it can quote, read once what the post waits for is in", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Yes", answers: { seq: 2 } }));
		let read: TeamMessage[] = [];
		const ready = vi.fn(async () => {
			read = [message(2, "Shall I?")];
		});
		const post = vi.fn(async (_conversation: unknown, _draft: { body: string; answers?: number }) => ({ taken: true }) as const);
		await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => read, post, ready });
		expect(ready).toHaveBeenCalledOnce();
		expect(post.mock.calls[0]?.[1]).toMatchObject({ body: "Yes", answers: 2 });
		expect(draft().answers).toBeUndefined();

		useComposerDrafts.getState().change(place, () => ({ body: "Again", answers: { seq: 9 } }));
		await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => read, post });
		expect(post.mock.calls[1]?.[1]).toMatchObject({ body: "Again", answers: undefined });
	});

	it("sends the draft as it is once what it waits for is in: a reply or a file taken away meanwhile stays away", async () => {
		const kept = file("a.txt");
		useComposerDrafts.getState().change(place, () => ({ body: "Yes", answers: { seq: 2 }, files: [kept, file("b.txt")] }));
		const post = vi.fn(
			async (_conversation: unknown, _draft: { answers?: number; files: readonly TeamDraftFile[] }) =>
				({ taken: true }) as const,
		);
		const ready = vi.fn(async () => {
			// What the quick message box (#3098) can still do while it waits.
			useComposerDrafts.getState().change(place, ({ files }) => ({ answers: undefined, files: files.slice(0, 1) }));
		});
		await sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [message(2, "Shall I?")], post, ready });
		expect(post.mock.calls[0]?.[1]).toMatchObject({ answers: undefined, files: [kept] });
	});

	it("posts at once, the draft as it is, for a box with nothing to wait for", () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Ship it", files: [file("a.txt")] }));
		const { post } = delayedPost();
		void sendComposerDraft(place, { conversation: CONVERSATION, messages: () => [], post });
		// No turn passed: Work's own boxes send just what they showed at Send.
		expect(post).toHaveBeenCalledOnce();
		expect(post.mock.calls[0]?.[1]).toMatchObject({ body: "Ship it", files: [{ fileName: "a.txt" }] });
	});
});
