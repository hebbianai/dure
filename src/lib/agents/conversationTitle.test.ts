import { describe, expect, it } from "vitest";
import { withReadableTitles } from "@/lib/agents/conversationTitle";

const titles = (...given: string[]) =>
	withReadableTitles(given.map((title, id) => ({ id, title })));

describe("withReadableTitles", () => {
	it("titles a conversation by its message's own words, not the dure send header", () => {
		expect(
			titles(
				"[dure send · unregistered] Check the changelog links.",
				"[dure send · from lead · label nightly] Bump the version",
			),
		).toEqual([
			{ id: 0, title: "Check the changelog links." },
			{ id: 1, title: "Bump the version" },
		]);
	});

	it("leaves a name as it is, and a title nothing would be left of", () => {
		expect(
			titles("Auth refactor", "[dure send · from lead]").map(({ title }) => title),
		).toEqual(["Auth refactor", "[dure send · from lead]"]);
	});
});
