import { describe, expect, it } from "vitest";
import { claudePastedText } from "@/lib/agents/claudePastedText";

describe("a prompt Claude Code recorded as a paste", () => {
	it("reads as it was sent, without Claude Code's envelope or the blank lines around it", () => {
		// As Claude Code 2.1 recorded a prompt the Host wrote.
		expect(
			claudePastedText(
				'\n\n<pasted_content id="ea9c">\nline one\nline two\n</pasted_content id="ea9c">\n',
			),
		).toBe("line one\nline two");
		expect(
			claudePastedText(
				'look:\n<pasted_content id="a1">\none\n</pasted_content id="a1">\nthanks',
			),
		).toBe("look:\none\nthanks");
	});

	it("leaves text that only mentions the tag as written", () => {
		for (const text of [
			"  plain text\n",
			'<pasted_content id="a1">\nnever closed',
			'<pasted_content id="a1">\nother\n</pasted_content id="b2">',
		])
			expect(claudePastedText(text)).toBe(text);
	});
});
