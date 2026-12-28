import { describe, expect, it } from "vitest";
import { messageQuote, newestToAnswer } from "@/lib/team/messageQuote";
import type { TeamMessage } from "@/lib/team/teamModel";

const message = (seq: number, extra: Partial<TeamMessage> = {}): TeamMessage => ({
	id: `c:${seq}`,
	conversation: "c",
	seq,
	author: "theo",
	body: "The release can go out **tomorrow**.\n\nOr on Monday.",
	mentions: [],
	clientId: `x${seq}`,
	createdAtMs: 0,
	replies: 0,
	...extra,
});

describe("messageQuote", () => {
	it("quotes the first line of the answered message, without its marks", () => {
		expect(messageQuote([message(1), message(2)], 1)).toEqual({
			is: "words",
			seq: 1,
			author: "theo",
			words: "The release can go out tomorrow.",
		});
	});

	it("names the files of a message without words", () => {
		const files = [
			{ id: "f1", name: "notes.md", mediaType: "text/markdown", bytes: 1, sha256: "a" },
			{ id: "f2", name: "shot.png", mediaType: "image/png", bytes: 1, sha256: "b" },
		];
		expect(messageQuote([message(1, { body: "", attachments: files })], 1)).toMatchObject({
			is: "words",
			words: "notes.md, shot.png",
		});
	});

	it("says that the answered message was deleted or removed, and quotes nothing of it", () => {
		expect(messageQuote([message(1, { body: "", deletedAtMs: 5 })], 1)).toEqual({ is: "deleted" });
		expect(messageQuote([message(1, { body: "", deletedAtMs: 5, shownAs: "removed" })], 1)).toEqual({ is: "removed" });
	});

	it("says only that one not read here is earlier", () => {
		expect(messageQuote([message(7)], 2)).toEqual({ is: "earlier" });
		expect(messageQuote(undefined, 2)).toEqual({ is: "earlier" });
	});
});

describe("newestToAnswer", () => {
	it("is the newest message that is still there", () => {
		expect(newestToAnswer([message(1), message(2), message(3, { body: "", deletedAtMs: 5 })])).toBe(2);
		expect(
			newestToAnswer([
				message(1),
				message(2, { ask: { state: "open", response: { kind: "secretElsewhere" } } }),
			]),
		).toBe(1);
		expect(newestToAnswer([])).toBeUndefined();
		expect(newestToAnswer(undefined)).toBeUndefined();
	});
});
