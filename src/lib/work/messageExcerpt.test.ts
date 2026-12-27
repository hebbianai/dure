import { describe, expect, it } from "vitest";
import { messageExcerpt } from "@/lib/work/messageExcerpt";

const shown = (body: string, query: string) =>
	messageExcerpt(body, query).map(({ text, match }) => (match ? `[${text}]` : text)).join("");

describe("what a found message shows (#3270)", () => {
	it("marks every word looked for, in any case, without Markdown's marks", () => {
		expect(shown("## Fixed\nThe **Pool** closed; pool size is 5.", "pool fixed")).toBe(
			"[Fixed] The [Pool] closed; [pool] size is 5.",
		);
		expect(shown("연결 풀 문서를 고쳤습니다.", "문서")).toBe("연결 풀 [문서]를 고쳤습니다.");
	});

	it("starts at a word a little before a match far into the message", () => {
		const text = shown(`${"word ".repeat(200)}then ECONNREFUSED came`, "econnrefused");
		expect(text).toBe("…word word word then [ECONNREFUSED] came");
	});

	it("starts at the match where no space stands before it", () => {
		expect(shown(`${"가".repeat(60)}연결`, "연결")).toBe("…[연결]");
	});

	it("marks a capital a search finds by its small letter, and cuts no character in half", () => {
		expect(shown("Sipariş İPTAL edildi", "iptal")).toBe("Sipariş [İPTAL] edildi");
		expect(shown(`pool${"x".repeat(235)}😀 and more`, "pool")).toBe(`[pool]${"x".repeat(235)}`);
	});

	it("takes the signs of a pattern as they are", () => {
		expect(shown("Cost (50%) a.b", "(50%) a.b")).toBe("Cost [(50%)] [a.b]");
	});

	it("shows the message as written where only its marks hold the word", () => {
		expect(shown("See [the page](https://example.com/pool)", "example.com")).toContain("[example.com]");
	});
});
