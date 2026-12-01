import { describe, expect, it } from "vitest";
import { parseHeldDraft } from "./heldPrompts";

describe("parseHeldDraft", () => {
	it("reads the Host's bounded preview and its revision", () => {
		expect(
			parseHeldDraft({ revision: "12", preview: "fix the flaky test" }),
		).toEqual({
			revision: 12n,
			preview: "fix the flaky test",
		});
		const longest = `${"사".repeat(200)}…`;
		expect(
			parseHeldDraft({ revision: "18446744073709551615", preview: longest }),
		).toEqual({
			revision: 18_446_744_073_709_551_615n,
			preview: longest,
		});
	});

	it("drops anything malformed rather than offering actions on it", () => {
		for (const value of [
			undefined,
			null,
			"text",
			{ revision: "0", preview: "x" },
			{ revision: "012", preview: "x" },
			{ revision: 12, preview: "x" },
			{ revision: "18446744073709551616", preview: "x" },
			{ revision: "12", preview: "" },
			{ revision: "12", preview: "x".repeat(202) },
			{ revision: "12" },
		]) {
			expect(parseHeldDraft(value), JSON.stringify(value)).toBeUndefined();
		}
	});
});
