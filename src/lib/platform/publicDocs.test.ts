import { describe, expect, it } from "vitest";
import { publicDocsUrl } from "@/lib/platform/publicDocs";

describe("publicDocsUrl", () => {
	it("opens the page in the reader's docs language, English otherwise", () => {
		expect(publicDocsUrl("ja", "privacy-and-telemetry")).toBe(
			"https://docs.dureai.dev/jp/privacy-and-telemetry",
		);
		expect(publicDocsUrl("zh", "privacy-and-telemetry")).toBe(
			"https://docs.dureai.dev/cn/privacy-and-telemetry",
		);
		expect(publicDocsUrl("pt", "privacy-and-telemetry")).toBe(
			"https://docs.dureai.dev/en/privacy-and-telemetry",
		);
	});

	it("jumps to the section's anchor in that language", () => {
		const section = { en: "a-b", cn: "c", jp: "j", ko: "k" };
		expect(publicDocsUrl("ko", "page", section)).toBe(
			"https://docs.dureai.dev/ko/page#k",
		);
		expect(publicDocsUrl("es", "page", section)).toBe(
			"https://docs.dureai.dev/en/page#a-b",
		);
	});
});
