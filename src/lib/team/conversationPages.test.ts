import { describe, expect, it } from "vitest";
import { type ConversationPages, withLatest, withOlder } from "@/lib/team/conversationPages";
import type { TeamMessage } from "@/lib/team/teamModel";

const page = (from: number, to: number, more: boolean, body = "first"): ConversationPages => ({
	messages: Array.from({ length: to - from + 1 }, (_, index) => ({ seq: from + index, body }) as TeamMessage),
	more,
});
const seqs = (pages: ConversationPages) => pages.messages.map((message) => message.seq);

describe("conversationPages", () => {
	it("keeps older pages before the newest one, and takes that one as read last", () => {
		const read = withOlder(withLatest(undefined, page(5, 8, true)), page(1, 4, false));
		const again = withLatest(read, page(6, 9, true, "again"));
		expect(seqs(again)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9]);
		expect(again.messages.map((message) => message.body)).toEqual([
			...Array(5).fill("first"),
			...Array(4).fill("again"),
		]);
		expect(again.more).toBe(false);
	});

	it("leaves no gap: older pages go when so much was said that the two no longer meet", () => {
		expect(withLatest(page(1, 4, false), page(9, 12, true))).toEqual(page(9, 12, true));
	});

	it("takes a page that holds everything as everything", () => {
		expect(seqs(withLatest(page(1, 4, false), page(3, 4, false)))).toEqual([3, 4]);
		expect(seqs(withLatest(page(1, 4, false), { messages: [], more: false }))).toEqual([]);
	});

	it("shows no message twice where an older page overlaps", () => {
		expect(seqs(withOlder(page(5, 6, true), page(3, 5, true)))).toEqual([3, 4, 5, 6]);
	});
});
