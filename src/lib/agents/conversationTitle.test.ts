import { describe, expect, it } from "vitest";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { withReadableTitles } from "@/lib/agents/conversationTitle";

const titles = (...given: string[]) =>
	withReadableTitles(given.map((title) => ({ title }))).map(({ title }) => title);

describe("withReadableTitles", () => {
	it("titles a conversation by its message's own words, not the dure send header", () => {
		expect(
			titles(
				"[dure send · unregistered] Check the changelog links.",
				"[dure send · from lead · label nightly] Bump the version\nand tag it",
			),
		).toEqual(["Check the changelog links.", "Bump the version and tag it"]);
	});

	it("leaves out the files a message had attached", () => {
		const message = buildPromptWithAttachments("Fix the header overlap", [
			"/Users/me/.dure/chat-attachments/Screenshot.png",
		]);
		expect(titles(message, `[dure send · from lead] ${message}`)).toEqual([
			"Fix the header overlap",
			"Fix the header overlap",
		]);
	});

	it("keeps a name exactly as it was given, whatever it says", () => {
		const names = [
			"Auth refactor",
			"Fix <task-notification> parsing in titles",
			"Strip <system-reminder> from titles",
			"π - notes",
		];
		expect(titles(...names)).toEqual(names);
	});

	it("keeps a title nothing would be left of", () => {
		expect(titles("[dure send · from lead]")).toEqual(["[dure send · from lead]"]);
	});
});
