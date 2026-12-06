import { describe, expect, it } from "vitest";
import { claudeCutPastedText } from "@/lib/agents/claudePastedText";

// claudePastedText itself is read against the shared table in
// scripts/claude-pasted-content-contract.test.mjs.

describe("a prompt cut short", () => {
	it("starts with the person's words when the cut took a long paste's closing tag", () => {
		const sent = `Look at this.\n${"x".repeat(5000)}`;
		const recorded = `\n\n<pasted_content id="ab79">\n${sent}\n</pasted_content id="ab79">\n`;
		// As a conversation file's recent prompts keep it.
		const cut = Array.from(recorded).slice(0, 4096).join("");
		expect(claudeCutPastedText(cut).startsWith("Look at this.\nxxx")).toBe(
			true,
		);
		expect(claudeCutPastedText(cut)).not.toContain("pasted_content");
		// Whole, it reads as sent.
		expect(claudeCutPastedText(recorded)).toBe(sent);
	});

	it("leaves a tag that does not start the prompt, or is closed, to the shared rule", () => {
		for (const text of [
			'see <pasted_content id="ab79">\nnot at the start',
			'<pasted_content id="AB79">\nanother shape',
		])
			expect(claudeCutPastedText(text)).toBe(text);
	});
});
