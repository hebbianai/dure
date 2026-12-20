import { describe, expect, it } from "vitest";
import { lineGoes, lineGone, lineNow, newestOwn, openedLine, type ReadingLine } from "@/lib/team/readingLine";
import type { TeamMessage } from "@/lib/team/teamModel";

const message = (seq: number, author: string): TeamMessage => ({
	id: `m${seq}`,
	conversation: "dm-1",
	seq,
	author,
	body: "words",
	mentions: [],
	clientId: `c${seq}`,
	createdAtMs: seq,
	replies: 0,
});

/** The line through each step: the newest message, the person's newest,
 * and whether they see the end. */
function through(line: ReadingLine, ...steps: [lastSeq: number, own: number, seen: boolean][]): ReadingLine {
	return steps.reduce((held, [lastSeq, own, seen]) => lineNow(held, lastSeq, own, seen), line);
}

describe("the line in an open conversation", () => {
	it("stands over nothing that comes while the person sees the end", () => {
		const opened = through(openedLine(4), [4, 0, true]);
		expect(lineGoes(opened)).toBe(false);
		const came = through(opened, [5, 0, true], [6, 0, true]);
		expect(came.after).toBe(6);
		expect(lineGoes(came)).toBe(false);
	});

	it("stands over what came while the window was behind or the timeline scrolled up, until a moment at the end", () => {
		const opened = through(openedLine(4), [4, 0, true]);
		const away = through(opened, [4, 0, false], [5, 0, false], [6, 0, false]);
		expect(away.after).toBe(4);
		// Nobody at the end, nothing to wait out.
		expect(lineGoes(away)).toBe(false);
		const back = lineNow(away, 6, 0, true);
		expect(back.after).toBe(4);
		expect(lineGoes(back)).toBe(true);
		// What comes in that moment stays under the line with the rest.
		const more = lineNow(back, 7, 0, true);
		expect(more.after).toBe(4);
		const gone = lineGone(more);
		expect(gone.after).toBe(7);
		expect(lineGoes(gone)).toBe(false);
		// Then what comes is read as it comes again.
		expect(lineNow(gone, 8, 0, true).after).toBe(8);
	});

	it("keeps the line where the conversation opened while it is not seen, and waits out the moment again when it is", () => {
		const opened = through(openedLine(2), [5, 0, true]);
		expect(opened.after).toBe(2);
		expect(lineGoes(opened)).toBe(true);
		// Away before the moment was over: the line stays, nothing waits.
		const away = lineNow(opened, 5, 0, false);
		expect(away.after).toBe(2);
		expect(lineGoes(away)).toBe(false);
		expect(lineGoes(lineNow(away, 5, 0, true))).toBe(true);
	});

	it("moves past what the person wrote, and reads what answers it while they see the end", () => {
		const opened = through(openedLine(2), [3, 0, true]);
		expect(lineGoes(opened)).toBe(true);
		const wrote = lineNow(opened, 4, 4, true);
		expect(wrote.after).toBe(4);
		expect(lineGoes(wrote)).toBe(false);
		expect(lineNow(wrote, 5, 4, true).after).toBe(5);
		// Written somewhere else while away: what came before it was read there.
		const elsewhere = through(openedLine(2), [6, 4, false]);
		expect(elsewhere.after).toBe(4);
	});

	it("is the same line while nothing moves it", () => {
		const seen = through(openedLine(2), [5, 0, true]);
		expect(lineNow(seen, 5, 0, true)).toBe(seen);
		const away = lineNow(seen, 5, 0, false);
		expect(lineNow(away, 6, 0, false)).toBe(away);
		const gone = lineGone(seen);
		expect(lineGone(gone)).toBe(gone);
	});

	it("knows the newest message the person wrote", () => {
		const messages = [message(1, "agent"), message(3, "me"), message(4, "agent")];
		expect(newestOwn(messages, "me")).toBe(3);
		expect(newestOwn(messages.slice(0, 1), "me")).toBe(0);
	});
});
